# OpenCamo Studio (Rust + Swift)

Alternativa **100% open-source y sin límites** a Camo Studio para sacarle todo el jugo a la cámara de tu iPhone en directos (**OBS Studio**, Discord, Zoom, Meet).

- **Sin marca de agua ni bloqueos de resolución** (720p, 1080p y **4K UHD hasta 60 fps**).
- **Motor Windows en Rust (`desktop/`):** Ultrarrápido, UI oscura fluida a 60fps (`egui`/`eframe`), decodificación GPU (**NVIDIA CUDA/NVDEC**, Direct3D 11), color grading en tiempo real, zoom/pan/rotación y presets.
- **Conexión por cable USB (`usbmuxd`) sin lag** + **Wi-Fi LAN con autodetección UDP**.
- **App nativa de iOS en Swift (`ios/`):** Usa `AVFoundation` + `VideoToolbox` (H.264 / HEVC 8-bit y 10-bit HDR, hasta 80 Mbps) con control remoto completo de lentes (`0.5x`, `1x`, `Telefoto`, `Frontal`), enfoque manual, ISO, velocidad de obturación, balance de blancos Kelvin/tinte, estabilización, linterna y **modo ahorro OLED** para streams largos.
- **Triple salida en Windows:**
  1. **OBS Directo vía SRT Ultra-Baja Latencia** (NVENC H.264/HEVC — sin plugins de OBS).
  2. **Ventana Clean Feed Pop-out** (captura directa de ventana en OBS a 0ms).
  3. **Cámara Virtual de Windows** (protocolo UnityCapture MIT en Rust puro para Discord, Zoom, Meet, Teams).

---

## 1. Ejecutar OpenCamo Studio en Windows

Requisitos:
- **FFmpeg** en el PATH (ya detectado en tu PC con soporte NVIDIA NVDEC/NVENC).
- **Para conexión por cable USB (recomendado para directos):** instala **Dispositivos Apple (Apple Devices)** desde Microsoft Store o **iTunes** (versión web de Apple) para activar el servicio `usbmuxd` en `127.0.0.1:27015`.

Compilar y ejecutar en modo Release (máximo rendimiento):
```powershell
cd desktop
cargo run --release
```
El ejecutable queda en `desktop/target/release/opencamo-studio.exe`.

> **Tip:** Puedes pulsar **"Probar Señal 60fps"** dentro de la app para probar el color grading, OBS SRT y la Cámara Virtual al instante sin tener el iPhone conectado todavía.

---

## 2. Compilar e instalar la App del iPhone sin tener Mac (100% gratis)

1. Crea un repositorio en tu cuenta de **GitHub** (puede ser privado o público) y sube esta carpeta `opencamo/`.
2. Ve a la pestaña **Actions** en GitHub → selecciona **"Build OpenCamo iOS (.ipa)"** → pulsa **Run workflow**.
3. En ~2 minutos GitHub compilará la app en macOS y te dejará listo el archivo descargable **`OpenCamo-iOS-IPA`** (`OpenCamo.ipa`).
4. Instala `OpenCamo.ipa` en tu iPhone desde Windows usando **Sideloadly** (https://sideloadly.io/) o **SideStore / AltStore** con tu Apple ID gratuito:
   - Conecta tu iPhone por cable USB.
   - Arrastra `OpenCamo.ipa` a Sideloadly y pulsa **Start**.
   - En el iPhone ve a **Ajustes → General → Gestión de VPN y dispositivos** y confía en tu perfil de desarrollador.
   - *(Con SideStore/AltStore la app se renueva sola por Wi-Fi cada 7 días).*

---

## 3. Conectar con OBS Studio (Máxima Calidad)

### Método A (Recomendado, 0 plugins): OBS SRT con NVIDIA NVENC
1. En OpenCamo Studio, activa **OBS SRT** (en el panel izquierdo o barra superior) y pulsa **Copiar URL**.
2. En **OBS Studio**, agrega una fuente **Fuente multimedia (Media Source)**.
3. Desmarca **"Archivo local"**.
4. En **Entrada (Input)** pega:
   ```text
   srt://127.0.0.1:49200?mode=caller&latency=20
   ```
5. Pon **Almacenamiento en búfer de red (Network Buffering)** en `0 MB` y marca **"Usar decodificación por hardware cuando esté disponible"**.

### Método B: Clean Feed Pop-out (0ms GPU)
1. Pulsa **Pop-out Clean Feed** en la barra superior de OpenCamo Studio.
2. En OBS agrega una **Captura de ventana (Window Capture)** apuntando a `OpenCamo Clean Feed (OBS)`.

---

## 4. Usar como Cámara Virtual en Discord / Zoom / Meet

OpenCamo implementa el protocolo abierto **UnityCapture** en Rust puro:
1. Descarga el filtro DirectShow open-source **UnityCapture** (MIT) desde GitHub (`schellingb/UnityCapture`) y ejecuta `Install/Install.bat` como administrador (solo se hace una vez).
2. Activa **Cámara Virtual** en OpenCamo Studio.
3. Selecciona **"Unity Video Capture"** en Discord, Zoom, Meet o Teams.
