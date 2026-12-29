use crate::protocol::{VideoCodec, VideoPacket};
use anyhow::{Context, Result};
use crossbeam_channel::Receiver;
use parking_lot::RwLock;
use std::io::{Read, Write};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;

#[cfg(windows)]
use std::os::windows::process::CommandExt;

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HwAccelMode {
    Auto,
    Cuda,
    D3d11va,
    Cpu,
}

impl HwAccelMode {
    pub fn label(self) -> &'static str {
        match self {
            Self::Auto => "Auto (GPU)",
            Self::Cuda => "NVIDIA CUDA / NVDEC",
            Self::D3d11va => "Direct3D 11 (DXVA)",
            Self::Cpu => "CPU Software",
        }
    }
}

#[derive(Debug, Clone)]
pub struct DecodedFrame {
    pub width: u32,
    pub height: u32,
    pub seq: u64,
    pub rgba: Vec<u8>,
}

pub struct VideoDecoder {
    stop: Arc<AtomicBool>,
    pub latest_frame: Arc<RwLock<Option<DecodedFrame>>>,
    pub decoded_count: Arc<AtomicU64>,
    pub active_backend: Arc<RwLock<String>>,
}

impl VideoDecoder {
    pub fn start(
        codec: VideoCodec,
        width: u32,
        height: u32,
        hwaccel: HwAccelMode,
        rx: Receiver<VideoPacket>,
        passthrough_tx: Option<crossbeam_channel::Sender<VideoPacket>>,
    ) -> Result<Self> {
        let stop = Arc::new(AtomicBool::new(false));
        let latest_frame = Arc::new(RwLock::new(None::<DecodedFrame>));
        let decoded_count = Arc::new(AtomicU64::new(0));
        let active_backend = Arc::new(RwLock::new(hwaccel.label().to_string()));

        let mut child = spawn_ffmpeg_decoder(codec, width, height, hwaccel)?;
        let mut stdin = child
            .stdin
            .take()
            .context("taking ffmpeg decoder stdin")?;
        let mut stdout = child
            .stdout
            .take()
            .context("taking ffmpeg decoder stdout")?;

        let stop_w = Arc::clone(&stop);
        let stop_r = Arc::clone(&stop);
        let latest_r = Arc::clone(&latest_frame);
        let count_r = Arc::clone(&decoded_count);

        // Writer thread: feeds incoming Annex-B NAL units into FFmpeg stdin
        std::thread::Builder::new()
            .name("opencamo-dec-in".to_string())
            .spawn(move || {
                while !stop_w.load(Ordering::Relaxed) {
                    match rx.recv_timeout(std::time::Duration::from_millis(100)) {
                        Ok(pkt) => {
                            if let Some(ref ptx) = passthrough_tx {
                                let _ = ptx.try_send(pkt.clone());
                            }
                            if stdin.write_all(&pkt.annex_b).is_err() {
                                break;
                            }
                            let _ = stdin.flush();
                        }
                        Err(crossbeam_channel::RecvTimeoutError::Timeout) => {}
                        Err(crossbeam_channel::RecvTimeoutError::Disconnected) => break,
                    }
                }
                drop(stdin);
                let _ = child.kill();
                let _ = child.wait();
            })
            .ok();

        // Reader thread: reads decoded RGBA8 frames from FFmpeg stdout
        let frame_bytes = (width as usize) * (height as usize) * 4;
        std::thread::Builder::new()
            .name("opencamo-dec-out".to_string())
            .spawn(move || {
                let mut buf = vec![0u8; frame_bytes];
                let mut seq = 0u64;
                while !stop_r.load(Ordering::Relaxed) {
                    if stdout.read_exact(&mut buf).is_err() {
                        break;
                    }
                    seq += 1;
                    count_r.store(seq, Ordering::Relaxed);
                    let mut slot = latest_r.write();
                    match slot.as_mut() {
                        Some(existing)
                            if existing.width == width
                                && existing.height == height
                                && existing.rgba.len() == frame_bytes =>
                        {
                            existing.rgba.copy_from_slice(&buf);
                            existing.seq = seq;
                        }
                        _ => {
                            *slot = Some(DecodedFrame {
                                width,
                                height,
                                seq,
                                rgba: buf.clone(),
                            });
                        }
                    }
                }
            })
            .ok();

        Ok(Self {
            stop,
            latest_frame,
            decoded_count,
            active_backend,
        })
    }

    pub fn stop(&self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

impl Drop for VideoDecoder {
    fn drop(&mut self) {
        self.stop();
    }
}

fn spawn_ffmpeg_decoder(
    codec: VideoCodec,
    width: u32,
    height: u32,
    hwaccel: HwAccelMode,
) -> Result<Child> {
    let mut cmd = Command::new("ffmpeg");
    cmd.args(["-hide_banner", "-loglevel", "error"]);
    cmd.args([
        "-fflags",
        "nobuffer",
        "-flags",
        "low_delay",
        "-probesize",
        "32768",
        "-analyzeduration",
        "0",
    ]);

    match hwaccel {
        HwAccelMode::Auto => {
            cmd.args(["-hwaccel", "auto"]);
        }
        HwAccelMode::Cuda => {
            cmd.args(["-hwaccel", "cuda"]);
        }
        HwAccelMode::D3d11va => {
            cmd.args(["-hwaccel", "d3d11va"]);
        }
        HwAccelMode::Cpu => {}
    }

    cmd.args(["-f", codec.ffmpeg_format(), "-i", "pipe:0"]);
    cmd.args([
        "-vf",
        &format!("scale={width}:{height}:flags=fast_bilinear"),
        "-pix_fmt",
        "rgba",
        "-f",
        "rawvideo",
        "pipe:1",
    ]);

    cmd.stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());

    #[cfg(windows)]
    cmd.creation_flags(CREATE_NO_WINDOW);

    cmd.spawn()
        .context("No se pudo iniciar `ffmpeg`. Asegúrate de tener FFmpeg en el PATH.")
}

/// Checks if `ffmpeg` is available on PATH and returns its version first line.
pub fn probe_ffmpeg() -> Option<String> {
    let mut cmd = Command::new("ffmpeg");
    cmd.arg("-version");
    #[cfg(windows)]
    cmd.creation_flags(CREATE_NO_WINDOW);

    let out = cmd.output().ok()?;
    let stdout = String::from_utf8_lossy(&out.stdout);
    stdout.lines().next().map(|s| s.to_string())
}
