use std::env;
use std::error::Error;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;

use futures_util::StreamExt;
use grammers_client::media::Media;
use grammers_client::message::{InputMessage, Message};
use grammers_client::update::Update;
use grammers_client::Client;
use grammers_mtsender::{SenderPool, UpdatesConfiguration};
use grammers_session::storages::SqliteSession;
use grammers_session::types::PeerRef;

const SESSION_PATH: &str = "data/bot.session";
const DEFAULT_WORK_DIR: &str = "tmp";
const DEFAULT_MAX_INPUT_MB: u64 = 50;
const DEFAULT_MAX_OUTPUT_MB: u64 = 120;

type AppResult<T> = Result<T, Box<dyn Error + Send + Sync>>;

#[derive(Clone)]
struct Config {
    ffmpeg: String,
    work_dir: PathBuf,
    max_input_bytes: u64,
    max_output_bytes: u64,
}

impl Config {
    fn from_env() -> Self {
        let max_input_mb = env_u64("MAX_INPUT_MB", DEFAULT_MAX_INPUT_MB).max(1);
        let max_output_mb = env_u64("MAX_OUTPUT_MB", DEFAULT_MAX_OUTPUT_MB).max(1);
        Self {
            ffmpeg: env::var("FFMPEG_PATH").unwrap_or_else(|_| "ffmpeg".to_string()),
            work_dir: PathBuf::from(
                env::var("WORK_DIR").unwrap_or_else(|_| DEFAULT_WORK_DIR.to_string()),
            ),
            max_input_bytes: max_input_mb.saturating_mul(1024 * 1024),
            max_output_bytes: max_output_mb.saturating_mul(1024 * 1024),
        }
    }
}

fn env_u64(name: &str, fallback: u64) -> u64 {
    env::var(name)
        .ok()
        .and_then(|value| value.parse::<u64>().ok())
        .unwrap_or(fallback)
}

fn required_env(name: &str) -> AppResult<String> {
    let value = env::var(name).map_err(|_| format!("Falta la variable de entorno {name}"))?;
    if value.trim().is_empty() || value.starts_with("PON_AQUI") {
        return Err(format!("Configura la variable {name} en FPS.ms antes de iniciar el bot").into());
    }
    Ok(value)
}

fn human_size(bytes: u64) -> String {
    if bytes >= 1024 * 1024 {
        format!("{:.1} MB", bytes as f64 / (1024.0 * 1024.0))
    } else {
        format!("{:.1} KB", bytes as f64 / 1024.0)
    }
}

fn check_ffmpeg(ffmpeg: &str) -> AppResult<()> {
    let result = Command::new(ffmpeg)
        .arg("-version")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();

    match result {
        Ok(status) if status.success() => Ok(()),
        Ok(_) => Err(format!("FFmpeg no pudo iniciarse usando FFMPEG_PATH={ffmpeg}").into()),
        Err(error) => Err(format!(
            "No encuentro FFmpeg ({ffmpeg}): {error}. Sube un binario compatible y configura FFMPEG_PATH."
        )
        .into()),
    }
}

fn compress_with_ffmpeg(config: &Config, input: &Path, output: &Path) -> AppResult<()> {
    let max_output = config.max_output_bytes.to_string();
    let result = Command::new(&config.ffmpeg)
        .args([
            "-hide_banner",
            "-loglevel",
            "error",
            "-nostdin",
            "-y",
            "-threads",
            "1",
            "-filter_threads",
            "1",
            "-filter_complex_threads",
            "1",
            "-i",
        ])
        .arg(input)
        .args([
            "-map",
            "0:v:0",
            "-map",
            "0:a?",
            "-vf",
            "scale=w='min(720,iw)':h=-2",
            "-c:v",
            "libx264",
            "-preset",
            "ultrafast",
            "-crf",
            "29",
            "-threads",
            "1",
            "-c:a",
            "aac",
            "-b:a",
            "96k",
            "-movflags",
            "+faststart",
            "-fs",
        ])
        .arg(max_output)
        .arg(output)
        .output()?;

    if !result.status.success() {
        let stderr = String::from_utf8_lossy(&result.stderr);
        let details = stderr.trim();
        let details = if details.is_empty() {
            "FFmpeg terminó con un error sin más detalles".to_string()
        } else {
            details.chars().take(900).collect::<String>()
        };
        return Err(format!("Error de FFmpeg: {details}").into());
    }

    let output_size = fs::metadata(output)?.len();
    if output_size == 0 {
        return Err("FFmpeg creó un archivo vacío".into());
    }
    if output_size >= config.max_output_bytes {
        return Err(format!(
            "El resultado alcanzó el límite de {}. No se envió para evitar mandar un vídeo truncado.",
            human_size(config.max_output_bytes)
        )
        .into());
    }
    Ok(())
}

async fn send_text(client: &Client, peer: PeerRef, text: &str) {
    if let Err(error) = client.send_message(peer, text).await {
        eprintln!("No se pudo enviar un mensaje a Telegram: {error}");
    }
}

async fn handle_message(client: &Client, message: Message, config: &Config) -> AppResult<()> {
    if message.outgoing() {
        return Ok(());
    }

    let Some(peer) = message.peer() else {
        return Ok(());
    };
    let Some(peer_ref) = peer.to_ref().await? else {
        eprintln!("No se pudo resolver el chat de un mensaje entrante");
        return Ok(());
    };

    let text = message.text().trim();
    if text == "/start" || text == "/help" {
        send_text(
            client,
            peer_ref,
            "🎬 ¡Hola! Envíame un vídeo y lo comprimiré.\n\nProcesaré un solo vídeo a la vez para cuidar la RAM.\n\nAjustes: entrada máxima 50 MB, salida máxima 120 MB y resolución máxima 720p.",
        )
        .await;
        return Ok(());
    }

    let media = message.media();
    let document = match media {
        Some(Media::Document(document))
            if document.raw.mime_type.to_ascii_lowercase().starts_with("video/") => document,
        Some(_) => {
            send_text(client, peer_ref, "Ese archivo no parece ser un vídeo. Envíame un vídeo MP4, MOV, MKV o similar.").await;
            return Ok(());
        }
        None => return Ok(()),
    };

    let advertised_size = document.raw.size as u64;
    if advertised_size > config.max_input_bytes {
        send_text(
            client,
            peer_ref,
            &format!(
                "El vídeo pesa {} y el límite configurado es {}. Este hosting tiene poco espacio; no puedo descargarlo de forma segura.",
                human_size(advertised_size),
                human_size(config.max_input_bytes)
            ),
        )
        .await;
        return Ok(());
    }

    fs::create_dir_all(&config.work_dir)?;
    let input = config.work_dir.join(format!("input-{}.media", message.id()));
    let output = config.work_dir.join(format!("compressed-{}.mp4", message.id()));

    send_text(client, peer_ref.clone(), "⏬ Vídeo recibido. Lo estoy descargando; después comenzará la compresión.").await;

    let operation: AppResult<(u64, u64)> = async {
        client.download_media(&document, &input).await?;
        let input_size = fs::metadata(&input)?.len();
        if input_size > config.max_input_bytes {
            return Err(format!(
                "El vídeo descargado supera el límite de {}.",
                human_size(config.max_input_bytes)
            )
            .into());
        }
        if input_size == 0 {
            return Err("El vídeo descargado está vacío".into());
        }

        let cfg = config.clone();
        let input_for_worker = input.clone();
        let output_for_worker = output.clone();
        tokio::task::spawn_blocking(move || {
            compress_with_ffmpeg(&cfg, &input_for_worker, &output_for_worker)
        })
        .await??;

        let output_size = fs::metadata(&output)?.len();
        Ok((input_size, output_size))
    }
    .await;

    let _ = fs::remove_file(&input);

    match operation {
        Ok((input_size, output_size)) => {
            let caption = format!(
                "✅ Vídeo comprimido\nAntes: {}\nDespués: {}",
                human_size(input_size),
                human_size(output_size)
            );
            let send_result: AppResult<()> = async {
                let uploaded = client.upload_file(&output).await?;
                let payload = InputMessage::new()
                    .text(caption)
                    .mime_type("video/mp4")
                    .file(uploaded);
                client.send_message(peer_ref, payload).await?;
                Ok(())
            }
            .await;
            let _ = fs::remove_file(&output);
            if let Err(error) = send_result {
                eprintln!("Error enviando el vídeo comprimido: {error}");
                return Err(error);
            }
        }
        Err(error) => {
            let _ = fs::remove_file(&output);
            let message_text = format!("❌ No se pudo comprimir el vídeo: {}", error);
            send_text(client, peer_ref, &message_text).await;
        }
    }

    Ok(())
}

async fn run() -> AppResult<()> {
    let api_id: i32 = required_env("TG_API_ID")?
        .parse()
        .map_err(|_| "TG_API_ID debe ser un número entero")?;
    let api_hash = required_env("TG_API_HASH")?;
    let bot_token = required_env("TG_BOT_TOKEN")?;
    let config = Config::from_env();

    check_ffmpeg(&config.ffmpeg)?;
    fs::create_dir_all("data")?;
    fs::create_dir_all(&config.work_dir)?;

    let session = Arc::new(SqliteSession::open(SESSION_PATH).await?);
    let SenderPool {
        runner,
        updates,
        handle,
    } = SenderPool::new(Arc::clone(&session), api_id);
    let client = Client::new(handle.clone());
    let sender_task = tokio::spawn(runner.run());

    if !client.is_authorized().await? {
        println!("Iniciando sesión del bot con Telegram...");
        client.bot_sign_in(&bot_token, &api_hash).await?;
        println!("Sesión iniciada.");
    }

    println!("Bot listo. Límite: un vídeo en proceso a la vez.");
    let mut updates = client
        .stream_updates(
            updates,
            UpdatesConfiguration {
                catch_up: true,
                ..Default::default()
            },
        )
        .await?;

    while let Some(update) = updates.next().await {
        match update? {
            Update::NewMessage(message) => {
                if let Err(error) = handle_message(&client, message, &config).await {
                    eprintln!("Error procesando actualización: {error}");
                }
            }
            _ => {}
        }
    }

    updates.sync_update_state().await;
    handle.quit();
    let _ = sender_task.await;
    Ok(())
}

#[tokio::main(flavor = "current_thread")]
async fn main() {
    if let Err(error) = run().await {
        eprintln!("Error fatal: {error}");
        std::process::exit(1);
    }
}
