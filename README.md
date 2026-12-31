# Telegram Video Compressor (Rust)

Bot de Telegram que descarga un vídeo, lo comprime con FFmpeg y devuelve el MP4. El código serializa el procesamiento: **solo un vídeo se procesa a la vez**.

## Compilación automática con GitHub Actions

1. Abre la pestaña **Actions** del repositorio.
2. Selecciona **Build Telegram compressor (Linux x86_64)**.
3. Pulsa **Run workflow** (también se ejecuta automáticamente en cada push a `main`).
4. Cuando termine correctamente, abre la ejecución y descarga el artefacto **fpsms-linux-x86_64**.
5. Descomprime el artefacto: contiene el ejecutable llamado `app`.

La compilación se realiza en un runner Linux de GitHub, no en FPS.ms. El ejecutable está preparado para Linux x86-64 con glibc; el sistema del contenedor debe ser compatible.

## Variables de entorno en FPS.ms

Configura estas variables en **Manage → Environment**. No subas credenciales reales al repositorio:

- `TG_API_ID`: API ID numérico de Telegram.
- `TG_API_HASH`: API hash de la aplicación.
- `TG_BOT_TOKEN`: token de BotFather.
- `FFMPEG_PATH`: ruta al ejecutable FFmpeg (por defecto `ffmpeg`).
- `MAX_INPUT_MB`: tamaño máximo de entrada, por defecto 50.
- `MAX_OUTPUT_MB`: tamaño máximo de salida, por defecto 120.
- `WORK_DIR`: carpeta temporal, por defecto `tmp`.

## Despliegue en FPS.ms

1. Descarga el artefacto de GitHub Actions y extrae el archivo `app`.
2. Sube `app` a la carpeta principal del contenedor.
3. En Startup configura el ejecutable como `app`.
4. Configura las variables de entorno indicadas arriba.
5. Proporciona un binario FFmpeg compatible con Linux que incluya el encoder `libx264`, y establece `FFMPEG_PATH` con su ruta.
6. Inicia el contenedor y revisa Console.

Si FPS.ms intenta compilar el código fuente, configura su modo de arranque para que ejecute el binario precompilado y no `cargo install`. No necesitas subir `Cargo.toml` ni `src/` para ejecutar el artefacto.

## Límites del plan gratuito

El plan de 128 MB RAM y 250 MB de almacenamiento es extremadamente limitado. Rust precompilado reduce el consumo de memoria de compilación a cero dentro del contenedor, pero no garantiza que bot + FFmpeg + vídeo quepan en RAM o disco. La compresión depende principalmente de CPU, códec, resolución y duración. El programa trabaja secuencialmente y limita FFmpeg a un hilo.

La configuración predeterminada limita los vídeos entrantes a 50 MB y los salientes a 120 MB para evitar llenar el almacenamiento. Ajusta esos límites solo si tienes espacio suficiente y has comprobado las restricciones de Telegram y del hosting.


Build workflow configured for GitHub Actions.
