# OpenCamo Wire Protocol Specification (v1)

Both the iOS sender (`ios/OpenCamo`) and Windows desktop receiver (`desktop/opencamo-studio`) communicate over a single TCP stream (tunneled over **USB via `usbmuxd`** or directly over **Wi-Fi LAN** on TCP port `49152`).

## Packet Framing

Every message starts with a **12-byte big-endian header**:

| Offset | Size | Field | Description |
|---|---|---|---|
| 0 | 4 | `magic` | ASCII `"OCAM"` (`0x4F 0x43 0x41 0x4D`) |
| 4 | 1 | `msg_type` | Message type ID |
| 5 | 3 | `reserved` | Zero bytes (`0x00 0x00 0x00`) |
| 8 | 4 | `payload_len` | Unsigned 32-bit big-endian payload length in bytes |
| 12 | `payload_len` | `payload` | Message payload |

## Message Types

### `0x01` — Video Access Unit (iPhone -> PC)
Payload layout:
- Byte `0`: Codec (`0` = H.264 Annex-B, `1` = HEVC/H.265 Annex-B)
- Byte `1`: Flags (`bit 0` = Keyframe / IDR)
- Bytes `2..10`: Presentation timestamp (`u64` big-endian, microseconds)
- Bytes `10..`: Annex-B byte stream (`00 00 00 01` prefixed NAL units, with SPS/PPS/VPS prepended on keyframes)

### `0x02` — Control Command (PC -> iPhone)
UTF-8 JSON payload representing camera configuration changes (`CameraControlCommand`).

### `0x03` — Device Capabilities & Telemetry (iPhone -> PC)
UTF-8 JSON payload containing device info, available lenses, parameter bounds (ISO/shutter/zoom), active settings, live FPS, bitrate, battery level, and thermal state.

### `0x04` — Audio Packet (iPhone -> PC, optional)
- Byte `0`: Format (`0` = PCM 16-bit LE 48kHz stereo, `1` = AAC-LC)
- Bytes `1..9`: PTS (`u64` big-endian, microseconds)
- Bytes `9..`: Audio samples

### `0x05` — Ping / Pong (Bidirectional)
- Bytes `0..8`: `u64` big-endian client timestamp in microseconds. Receiver echoes back immediately with type `0x05` for RTT measurement.

## Wi-Fi Auto-Discovery (UDP Port `49153`)
Every 2 seconds while waiting/streaming, the iOS app broadcasts a UTF-8 JSON beacon to `255.255.255.255:49153`:
```json
{
  "app": "OpenCamo",
  "version": 1,
  "device_name": "iPhone 15 Pro",
  "model": "iPhone16,1",
  "port": 49152
}
```
