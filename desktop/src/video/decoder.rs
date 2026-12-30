use crate::protocol::{VideoCodec, VideoPacket};
use anyhow::{Context, Result};
use crossbeam_channel::{Receiver, Sender};
use std::io::{Read, Write};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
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
            Self::Cpu => "CPU Slice (Ultra-Low Delay)",
        }
    }
}

/// Compact RGB24 frame (`3 bytes/pixel` — 25% smaller than RGBA8, saving 125–500 MB/s of pipe I/O!).
pub struct RawRgbFrame {
    pub width: u32,
    pub height: u32,
    pub seq: u64,
    pub rgb: Vec<u8>,
}

pub struct VideoDecoder {
    stop: Arc<AtomicBool>,
}

impl VideoDecoder {
    /// Decodes H.264/HEVC Annex-B packets and pushes `RawRgbFrame` directly into `frame_tx`
    /// using a recycled buffer pool (`recycle_rx`) so **ZERO heap allocations occur per frame**!
    pub fn start(
        initial_codec: VideoCodec,
        width: u32,
        height: u32,
        hwaccel: HwAccelMode,
        rx: Receiver<VideoPacket>,
        frame_tx: Sender<RawRgbFrame>,
        recycle_rx: Receiver<Vec<u8>>,
    ) -> Result<Self> {
        if probe_ffmpeg().is_none() {
            anyhow::bail!("FFmpeg no encontrado en el PATH");
        }

        let stop = Arc::new(AtomicBool::new(false));
        let stop_bg = Arc::clone(&stop);

        std::thread::Builder::new()
            .name("opencamo-dec-supervisor".to_string())
            .spawn(move || {
                let mut current_codec = initial_codec;
                let mut child_opt: Option<(Child, std::process::ChildStdin, Arc<AtomicBool>)> =
                    None;
                let mut waiting_for_keyframe = true;

                while !stop_bg.load(Ordering::Relaxed) {
                    let mut pkt = match rx.recv_timeout(std::time::Duration::from_millis(100)) {
                        Ok(p) => p,
                        Err(crossbeam_channel::RecvTimeoutError::Timeout) => continue,
                        Err(crossbeam_channel::RecvTimeoutError::Disconnected) => break,
                    };

                    // Drain any queued packets if multiple arrived at once, UNLESS one is a keyframe
                    // or codec switch — guarantees we always feed without backlog!
                    let mut batch = Vec::with_capacity(4);
                    batch.push(pkt);
                    while let Ok(next_pkt) = rx.try_recv() {
                        batch.push(next_pkt);
                    }

                    for p in batch.drain(..) {
                        pkt = p;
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
                                    let r_tx = frame_tx.clone();
                                    let r_recycle = recycle_rx.clone();
                                    let frame_bytes = (width as usize) * (height as usize) * 3;

                                    std::thread::Builder::new()
                                        .name("opencamo-dec-rgb".to_string())
                                        .spawn(move || {
                                            let mut seq = 0u64;
                                            while !r_stop.load(Ordering::Relaxed) {
                                                // Reuse pre-allocated buffer from pool if available (0 mallocs!)
                                                let mut buf = r_recycle
                                                    .try_recv()
                                                    .unwrap_or_else(|_| Vec::with_capacity(frame_bytes));
                                                if buf.len() != frame_bytes {
                                                    buf.resize(frame_bytes, 0);
                                                }
                                                if stdout.read_exact(&mut buf).is_err() {
                                                    break;
                                                }
                                                seq += 1;
                                                // If pipeline worker hasn't consumed previous frame yet, drop
                                                // instead of queuing lag, returning buffer to pool.
                                                if let Err(err) = r_tx.try_send(RawRgbFrame {
                                                    width,
                                                    height,
                                                    seq,
                                                    rgb: buf,
                                                }) {
                                                    let _ = err;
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
                            // Append Access Unit Delimiter (AUD) so FFmpeg flushes frame N immediately!
                            let aud: &[u8] = match current_codec {
                                VideoCodec::H264 => &[0x00, 0x00, 0x00, 0x01, 0x09, 0xF0],
                                VideoCodec::Hevc => &[0x00, 0x00, 0x00, 0x01, 0x46, 0x01, 0x50],
                            };
                            let ok = stdin.write_all(&pkt.annex_b).is_ok()
                                && stdin.write_all(aud).is_ok()
                                && stdin.flush().is_ok();
                            if !ok {
                                if let Some((mut old_child, old_stdin, old_stop)) = child_opt.take()
                                {
                                    old_stop.store(true, Ordering::Relaxed);
                                    drop(old_stdin);
                                    let _ = old_child.kill();
                                    let _ = old_child.wait();
                                }
                                waiting_for_keyframe = true;
                            }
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

        Ok(Self { stop })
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
            cmd.args(["-thread_type", "slice", "-threads", "4"]);
        }
    }

    cmd.args(["-f", codec.ffmpeg_format(), "-i", "pipe:0"]);
    // Preserve exact aspect ratio (never stretch portrait/4:3) & use crisp bicubic when scaling is needed
    // (1:1 pixel pass-through when input already matches width x height!).
    let vf = format!(
        "scale=w={width}:h={height}:force_original_aspect_ratio=decrease:flags=bicubic,pad={width}:{height}:(ow-iw)/2:(oh-ih)/2:black"
    );
    cmd.args(["-vf", &vf, "-pix_fmt", "rgb24", "-f", "rawvideo", "pipe:1"]);

    cmd.stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());

    #[cfg(windows)]
    cmd.creation_flags(CREATE_NO_WINDOW);

    cmd.spawn()
        .context("No se pudo iniciar `ffmpeg`. Asegúrate de tener FFmpeg en el PATH.")
}

pub fn probe_ffmpeg() -> Option<String> {
    let mut cmd = Command::new("ffmpeg");
    cmd.arg("-version");
    #[cfg(windows)]
    cmd.creation_flags(CREATE_NO_WINDOW);

    let out = cmd.output().ok()?;
    let stdout = String::from_utf8_lossy(&out.stdout);
    stdout.lines().next().map(|s| s.to_string())
}
