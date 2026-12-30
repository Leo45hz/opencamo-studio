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
        initial_codec: VideoCodec,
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

        // Verify ffmpeg is launchable immediately
        if probe_ffmpeg().is_none() {
            anyhow::bail!("FFmpeg no encontrado en el PATH");
        }

        let stop_bg = Arc::clone(&stop);
        let latest_bg = Arc::clone(&latest_frame);
        let count_bg = Arc::clone(&decoded_count);

        std::thread::Builder::new()
            .name("opencamo-dec-supervisor".to_string())
            .spawn(move || {
                let mut current_codec = initial_codec;
                let mut child_opt: Option<(Child, std::process::ChildStdin, Arc<AtomicBool>)> = None;
                let mut waiting_for_keyframe = true;

                while !stop_bg.load(Ordering::Relaxed) {
                    let pkt = match rx.recv_timeout(std::time::Duration::from_millis(100)) {
                        Ok(p) => p,
                        Err(crossbeam_channel::RecvTimeoutError::Timeout) => continue,
                        Err(crossbeam_channel::RecvTimeoutError::Disconnected) => break,
                    };

                    if let Some(ref ptx) = passthrough_tx {
                        let _ = ptx.try_send(pkt.clone());
                    }

                    // Auto-switch decoder if iPhone sends a different codec (e.g. H264 vs HEVC)
                    if child_opt.is_some() && pkt.codec != current_codec {
                        if let Some((mut old_child, old_stdin, old_stop)) = child_opt.take() {
                            old_stop.store(true, Ordering::Relaxed);
                            drop(old_stdin);
                            let _ = old_child.kill();
                            let _ = old_child.wait();
                        }
                        current_codec = pkt.codec;
                        waiting_for_keyframe = true;
                    }

                    // Never feed partial non-keyframes into a fresh FFmpeg pipe!
                    if waiting_for_keyframe {
                        if !pkt.is_keyframe {
                            continue;
                        }
                        current_codec = pkt.codec;
                        match spawn_ffmpeg_decoder(current_codec, width, height, hwaccel) {
                            Ok(mut child) => {
                                let Some(stdin) = child.stdin.take() else {
                                    let _ = child.kill();
                                    continue;
                                };
                                let Some(mut stdout) = child.stdout.take() else {
                                    let _ = child.kill();
                                    continue;
                                };
                                let reader_stop = Arc::new(AtomicBool::new(false));
                                let r_stop = Arc::clone(&reader_stop);
                                let r_latest = Arc::clone(&latest_bg);
                                let r_count = Arc::clone(&count_bg);
                                let frame_bytes = (width as usize) * (height as usize) * 4;

                                std::thread::Builder::new()
                                    .name("opencamo-dec-out".to_string())
                                    .spawn(move || {
                                        let mut buf = vec![0u8; frame_bytes];
                                        while !r_stop.load(Ordering::Relaxed) {
                                            if stdout.read_exact(&mut buf).is_err() {
                                                break;
                                            }
                                            let seq = r_count.fetch_add(1, Ordering::Relaxed) + 1;
                                            let mut slot = r_latest.write();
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

                                child_opt = Some((child, stdin, reader_stop));
                                waiting_for_keyframe = false;
                            }
                            Err(e) => {
                                tracing::error!("Failed spawning ffmpeg decoder: {e}");
                                continue;
                            }
                        }
                    }

                    if let Some((_, ref mut stdin, _)) = child_opt {
                        // Append Access Unit Delimiter (AUD) NAL unit after every packet so FFmpeg's
                        // Annex-B parser flushes this frame to the GPU immediately (0-frame parser lag!)
                        let aud: &[u8] = match current_codec {
                            VideoCodec::H264 => &[0x00, 0x00, 0x00, 0x01, 0x09, 0xF0],
                            VideoCodec::Hevc => &[0x00, 0x00, 0x00, 0x01, 0x46, 0x01, 0x50],
                        };
                        let write_ok = stdin.write_all(&pkt.annex_b).is_ok()
                            && stdin.write_all(aud).is_ok()
                            && stdin.flush().is_ok();
                        if !write_ok {
                            if let Some((mut old_child, old_stdin, old_stop)) = child_opt.take() {
                                old_stop.store(true, Ordering::Relaxed);
                                drop(old_stdin);
                                let _ = old_child.kill();
                                let _ = old_child.wait();
                            }
                            waiting_for_keyframe = true;
                        }
                    }
                }

                if let Some((mut old_child, old_stdin, old_stop)) = child_opt.take() {
                    old_stop.store(true, Ordering::Relaxed);
                    drop(old_stdin);
                    let _ = old_child.kill();
                    let _ = old_child.wait();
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
    // NOTE: Do NOT pass `-fflags nobuffer` here — in FFmpeg 9.x it discards the initial
    // SPS/PPS/IDR keyframe consumed during stream probing on non-seekable pipe:0!
    // `-fpsprobesize 0 -probesize 32768 -analyzeduration 0` rewinds the probe buffer
    // cleanly and decodes from Frame #0 on both H.264 and HEVC!
    cmd.args([
        "-fpsprobesize",
        "0",
        "-probesize",
        "32768",
        "-analyzeduration",
        "0",
        "-flags",
        "low_delay",
    ]);

    match hwaccel {
        HwAccelMode::Auto => {
            cmd.args(["-threads", "1", "-hwaccel", "auto"]);
        }
        HwAccelMode::Cuda => {
            cmd.args(["-threads", "1", "-hwaccel", "cuda"]);
        }
        HwAccelMode::D3d11va => {
            cmd.args(["-threads", "1", "-hwaccel", "d3d11va"]);
        }
        HwAccelMode::Cpu => {
            // Slice threading avoids 8-16 frame buffering lag of frame-level multithreading!
            cmd.args(["-thread_type", "slice", "-threads", "4"]);
        }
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
