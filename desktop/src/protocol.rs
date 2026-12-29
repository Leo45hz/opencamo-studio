use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use std::io::{Read, Write};

pub const MAGIC: [u8; 4] = *b"OCAM";
pub const DEFAULT_TCP_PORT: u16 = 54321;
pub const DEFAULT_DISCOVERY_PORT: u16 = 54322;
pub const DEFAULT_USB_LOOPBACK_PORT: u16 = 54323;
pub const MAX_PACKET_SIZE: usize = 32 * 1024 * 1024; // 32 MB safety cap

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum MessageType {
    Video = 0x01,
    Control = 0x02,
    Telemetry = 0x03,
    Audio = 0x04,
    PingPong = 0x05,
}

impl TryFrom<u8> for MessageType {
    type Error = anyhow::Error;
    fn try_from(v: u8) -> Result<Self> {
        match v {
            0x01 => Ok(Self::Video),
            0x02 => Ok(Self::Control),
            0x03 => Ok(Self::Telemetry),
            0x04 => Ok(Self::Audio),
            0x05 => Ok(Self::PingPong),
            other => bail!("Unknown OpenCamo message type: 0x{other:02X}"),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum VideoCodec {
    H264,
    Hevc,
}

impl VideoCodec {
    pub fn as_byte(self) -> u8 {
        match self {
            Self::H264 => 0,
            Self::Hevc => 1,
        }
    }

    pub fn from_byte(b: u8) -> Self {
        match b {
            1 => Self::Hevc,
            _ => Self::H264,
        }
    }

    pub fn ffmpeg_format(self) -> &'static str {
        match self {
            Self::H264 => "h264",
            Self::Hevc => "hevc",
        }
    }

    pub fn display_name(self) -> &'static str {
        match self {
            Self::H264 => "H.264",
            Self::Hevc => "HEVC (H.265)",
        }
    }
}

#[derive(Debug, Clone)]
pub struct VideoPacket {
    pub codec: VideoCodec,
    pub is_keyframe: bool,
    pub pts_us: u64,
    pub annex_b: Vec<u8>,
}

#[derive(Debug, Clone)]
pub struct AudioPacket {
    pub format: u8,
    pub pts_us: u64,
    pub data: Vec<u8>,
}

#[derive(Debug, Clone)]
pub enum FrameMessage {
    Video(VideoPacket),
    Control(CameraControlCommand),
    Telemetry(DeviceTelemetry),
    Audio(AudioPacket),
    PingPong(u64),
}

/// Commands sent from Windows Studio -> iPhone
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct CameraControlCommand {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub lens_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub width: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub height: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fps: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bitrate_mbps: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub codec: Option<VideoCodec>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hdr_10bit: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub zoom: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub focus_mode: Option<String>, // "auto", "locked", "manual"
    #[serde(skip_serializing_if = "Option::is_none")]
    pub focus_position: Option<f32>, // 0.0..1.0
    #[serde(skip_serializing_if = "Option::is_none")]
    pub exposure_mode: Option<String>, // "auto", "locked", "manual"
    #[serde(skip_serializing_if = "Option::is_none")]
    pub iso: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub shutter_denominator: Option<f32>, // e.g., 60.0 -> 1/60s, 120.0 -> 1/120s
    #[serde(skip_serializing_if = "Option::is_none")]
    pub exposure_bias: Option<f32>, // EV -2.0..+2.0
    #[serde(skip_serializing_if = "Option::is_none")]
    pub wb_mode: Option<String>, // "auto", "locked", "manual"
    #[serde(skip_serializing_if = "Option::is_none")]
    pub wb_temperature: Option<f32>, // Kelvin 2500..8000
    #[serde(skip_serializing_if = "Option::is_none")]
    pub wb_tint: Option<f32>, // -150..+150
    #[serde(skip_serializing_if = "Option::is_none")]
    pub torch_level: Option<f32>, // 0.0..1.0
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stabilization: Option<String>, // "off", "standard", "cinematic", "cinematic_extended"
    #[serde(skip_serializing_if = "Option::is_none")]
    pub orientation: Option<String>, // "landscape_right", "landscape_left", "portrait"
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dim_screen: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub request_keyframe: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LensInfo {
    pub id: String,
    pub name: String,
    pub position: String, // "back" | "front"
    pub min_zoom: f32,
    pub max_zoom: f32,
    pub min_iso: f32,
    pub max_iso: f32,
    pub min_shutter_denom: f32,
    pub max_shutter_denom: f32,
    pub has_torch: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DeviceTelemetry {
    pub device_name: String,
    pub model: String,
    pub ios_version: String,
    pub battery_level: f32, // 0.0..1.0
    pub battery_charging: bool,
    pub thermal_state: String, // "nominal", "fair", "serious", "critical"
    pub active_lens_id: String,
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub actual_fps: f32,
    pub bitrate_mbps: f32,
    pub codec: VideoCodec,
    pub hdr_10bit: bool,
    pub zoom: f32,
    pub focus_mode: String,
    pub focus_position: f32,
    pub exposure_mode: String,
    pub iso: f32,
    pub shutter_denominator: f32,
    pub exposure_bias: f32,
    pub wb_mode: String,
    pub wb_temperature: f32,
    pub wb_tint: f32,
    pub torch_level: f32,
    pub stabilization: String,
    pub orientation: String,
    pub dim_screen: bool,
    pub lenses: Vec<LensInfo>,
}

impl Default for DeviceTelemetry {
    fn default() -> Self {
        Self {
            device_name: "Disconnected".to_string(),
            model: "-".to_string(),
            ios_version: "-".to_string(),
            battery_level: 1.0,
            battery_charging: false,
            thermal_state: "nominal".to_string(),
            active_lens_id: "wide".to_string(),
            width: 1920,
            height: 1080,
            fps: 60,
            actual_fps: 0.0,
            bitrate_mbps: 25.0,
            codec: VideoCodec::Hevc,
            hdr_10bit: false,
            zoom: 1.0,
            focus_mode: "auto".to_string(),
            focus_position: 0.5,
            exposure_mode: "auto".to_string(),
            iso: 100.0,
            shutter_denominator: 120.0,
            exposure_bias: 0.0,
            wb_mode: "auto".to_string(),
            wb_temperature: 5600.0,
            wb_tint: 0.0,
            torch_level: 0.0,
            stabilization: "standard".to_string(),
            orientation: "landscape_right".to_string(),
            dim_screen: false,
            lenses: vec![
                LensInfo {
                    id: "wide".to_string(),
                    name: "Wide 1x (24mm)".to_string(),
                    position: "back".to_string(),
                    min_zoom: 1.0,
                    max_zoom: 8.0,
                    min_iso: 32.0,
                    max_iso: 3200.0,
                    min_shutter_denom: 24.0,
                    max_shutter_denom: 4000.0,
                    has_torch: true,
                },
                LensInfo {
                    id: "ultrawide".to_string(),
                    name: "Ultra Wide 0.5x (13mm)".to_string(),
                    position: "back".to_string(),
                    min_zoom: 1.0,
                    max_zoom: 4.0,
                    min_iso: 32.0,
                    max_iso: 3200.0,
                    min_shutter_denom: 24.0,
                    max_shutter_denom: 4000.0,
                    has_torch: true,
                },
                LensInfo {
                    id: "telephoto".to_string(),
                    name: "Telephoto 3x (77mm)".to_string(),
                    position: "back".to_string(),
                    min_zoom: 1.0,
                    max_zoom: 10.0,
                    min_iso: 32.0,
                    max_iso: 3200.0,
                    min_shutter_denom: 24.0,
                    max_shutter_denom: 4000.0,
                    has_torch: true,
                },
                LensInfo {
                    id: "front".to_string(),
                    name: "Front TrueDepth".to_string(),
                    position: "front".to_string(),
                    min_zoom: 1.0,
                    max_zoom: 2.0,
                    min_iso: 32.0,
                    max_iso: 2000.0,
                    min_shutter_denom: 24.0,
                    max_shutter_denom: 2000.0,
                    has_torch: false,
                },
            ],
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DiscoveryBeacon {
    pub app: String,
    pub version: u32,
    pub device_name: String,
    pub model: String,
    pub port: u16,
}

pub fn write_packet<W: Write>(writer: &mut W, msg_type: MessageType, payload: &[u8]) -> Result<()> {
    let mut header = [0u8; 12];
    header[0..4].copy_from_slice(&MAGIC);
    header[4] = msg_type as u8;
    header[8..12].copy_from_slice(&(payload.len() as u32).to_be_bytes());
    writer.write_all(&header)?;
    writer.write_all(payload)?;
    writer.flush()?;
    Ok(())
}

pub fn write_control<W: Write>(writer: &mut W, cmd: &CameraControlCommand) -> Result<()> {
    let json = serde_json::to_vec(cmd)?;
    write_packet(writer, MessageType::Control, &json)
}

pub fn write_ping<W: Write>(writer: &mut W, ts_us: u64) -> Result<()> {
    write_packet(writer, MessageType::PingPong, &ts_us.to_be_bytes())
}

pub fn read_message<R: Read>(reader: &mut R) -> Result<FrameMessage> {
    let mut header = [0u8; 12];
    reader.read_exact(&mut header).context("reading header")?;

    if header[0..4] != MAGIC {
        bail!(
            "Invalid OpenCamo magic: {:02X} {:02X} {:02X} {:02X}",
            header[0],
            header[1],
            header[2],
            header[3]
        );
    }

    let msg_type = MessageType::try_from(header[4])?;
    let payload_len = u32::from_be_bytes([header[8], header[9], header[10], header[11]]) as usize;

    if payload_len > MAX_PACKET_SIZE {
        bail!("Packet too large: {payload_len} bytes");
    }

    let mut payload = vec![0u8; payload_len];
    if payload_len > 0 {
        reader
            .read_exact(&mut payload)
            .context("reading packet payload")?;
    }

    match msg_type {
        MessageType::Video => {
            if payload.len() < 10 {
                bail!("Video packet too short: {} bytes", payload.len());
            }
            let codec = VideoCodec::from_byte(payload[0]);
            let is_keyframe = (payload[1] & 0x01) != 0;
            let pts_us = u64::from_be_bytes(payload[2..10].try_into().unwrap());
            let annex_b = payload[10..].to_vec();
            Ok(FrameMessage::Video(VideoPacket {
                codec,
                is_keyframe,
                pts_us,
                annex_b,
            }))
        }
        MessageType::Control => {
            let cmd: CameraControlCommand =
                serde_json::from_slice(&payload).context("parsing control JSON")?;
            Ok(FrameMessage::Control(cmd))
        }
        MessageType::Telemetry => {
            let tel: DeviceTelemetry =
                serde_json::from_slice(&payload).context("parsing telemetry JSON")?;
            Ok(FrameMessage::Telemetry(tel))
        }
        MessageType::Audio => {
            if payload.len() < 9 {
                bail!("Audio packet too short");
            }
            let format = payload[0];
            let pts_us = u64::from_be_bytes(payload[1..9].try_into().unwrap());
            Ok(FrameMessage::Audio(AudioPacket {
                format,
                pts_us,
                data: payload[9..].to_vec(),
            }))
        }
        MessageType::PingPong => {
            if payload.len() < 8 {
                bail!("PingPong packet too short");
            }
            let ts_us = u64::from_be_bytes(payload[0..8].try_into().unwrap());
            Ok(FrameMessage::PingPong(ts_us))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    #[test]
    fn roundtrip_control_and_ping_and_video() {
        let mut buf = Vec::new();
        let cmd = CameraControlCommand {
            lens_id: Some("ultrawide".to_string()),
            width: Some(3840),
            height: Some(2160),
            fps: Some(60),
            codec: Some(VideoCodec::Hevc),
            ..Default::default()
        };
        write_control(&mut buf, &cmd).unwrap();
        write_ping(&mut buf, 123_456_789).unwrap();

        // Video packet
        let mut vpayload = Vec::new();
        vpayload.push(VideoCodec::Hevc.as_byte());
        vpayload.push(0x01); // keyframe
        vpayload.extend_from_slice(&999_000u64.to_be_bytes());
        vpayload.extend_from_slice(&[0x00, 0x00, 0x00, 0x01, 0x40, 0x01]);
        write_packet(&mut buf, MessageType::Video, &vpayload).unwrap();

        let mut cursor = Cursor::new(buf);
        match read_message(&mut cursor).unwrap() {
            FrameMessage::Control(parsed) => {
                assert_eq!(parsed.lens_id.as_deref(), Some("ultrawide"));
                assert_eq!(parsed.width, Some(3840));
                assert_eq!(parsed.fps, Some(60));
                assert_eq!(parsed.codec, Some(VideoCodec::Hevc));
            }
            other => panic!("expected control, got {other:?}"),
        }

        match read_message(&mut cursor).unwrap() {
            FrameMessage::PingPong(ts) => assert_eq!(ts, 123_456_789),
            other => panic!("expected pingpong, got {other:?}"),
        }

        match read_message(&mut cursor).unwrap() {
            FrameMessage::Video(v) => {
                assert_eq!(v.codec, VideoCodec::Hevc);
                assert!(v.is_keyframe);
                assert_eq!(v.pts_us, 999_000);
                assert_eq!(v.annex_b, vec![0x00, 0x00, 0x00, 0x01, 0x40, 0x01]);
            }
            other => panic!("expected video, got {other:?}"),
        }
    }
}
