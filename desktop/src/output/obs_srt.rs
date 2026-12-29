use anyhow::{Context, Result};
use crossbeam_channel::{bounded, Sender};
use std::io::Write;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

#[cfg(windows)]
use std::os::windows::process::CommandExt;

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ObsEncoder {
    NvencH264,
    NvencHevc,
    X264Cpu,
}

impl ObsEncoder {
    pub fn label(self) -> &'static str {
        match self {
            Self::NvencH264 => "NVIDIA NVENC H.264 (Ultra Low Latency)",
            Self::NvencHevc => "NVIDIA NVENC HEVC (4K High Quality)",
            Self::X264Cpu => "CPU x264 (Fallback)",
        }
    }
}

pub struct ObsSrtOutput {
    frame_tx: Sender<Vec<u8>>,
    stop: Arc<AtomicBool>,
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub port: u16,
    pub encoder: ObsEncoder,
}

impl ObsSrtOutput {
    pub fn start(
        width: u32,
        height: u32,
        fps: u32,
        port: u16,
        encoder: ObsEncoder,
        bitrate_mbps: u32,
    ) -> Result<Self> {
        let mut child = spawn_srt_ffmpeg(width, height, fps, port, encoder, bitrate_mbps)?;
        let mut stdin = child
            .stdin
            .take()
            .context("taking ffmpeg SRT output stdin")?;

        let (frame_tx, frame_rx) = bounded::<Vec<u8>>(2);
        let stop = Arc::new(AtomicBool::new(false));
        let stop_bg = Arc::clone(&stop);

        std::thread::Builder::new()
            .name("opencamo-obs-srt".to_string())
            .spawn(move || {
                while !stop_bg.load(Ordering::Relaxed) {
                    match frame_rx.recv_timeout(std::time::Duration::from_millis(100)) {
                        Ok(rgba) => {
                            if stdin.write_all(&rgba).is_err() {
                                break;
                            }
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

        Ok(Self {
            frame_tx,
            stop,
            width,
            height,
            fps,
            port,
            encoder,
        })
    }

    pub fn push_rgba(&self, rgba: &[u8]) {
        let expected = (self.width as usize) * (self.height as usize) * 4;
        if rgba.len() == expected {
            // Non-blocking: drop frame if encoder is busy rather than queuing latency
            let _ = self.frame_tx.try_send(rgba.to_vec());
        }
    }

    pub fn obs_url(&self) -> String {
        format!("srt://127.0.0.1:{}?mode=caller&latency=20", self.port)
    }

    pub fn stop(&self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

impl Drop for ObsSrtOutput {
    fn drop(&mut self) {
        self.stop();
    }
}

fn spawn_srt_ffmpeg(
    width: u32,
    height: u32,
    fps: u32,
    port: u16,
    encoder: ObsEncoder,
    bitrate_mbps: u32,
) -> Result<Child> {
    let mut cmd = Command::new("ffmpeg");
    cmd.args(["-hide_banner", "-loglevel", "error"]);
    cmd.args([
        "-f",
        "rawvideo",
        "-pix_fmt",
        "rgba",
        "-s",
        &format!("{width}x{height}"),
        "-r",
        &fps.to_string(),
        "-i",
        "pipe:0",
    ]);

    let bitrate = format!("{}M", bitrate_mbps.clamp(5, 100));
    let bufsize = format!("{}M", (bitrate_mbps.clamp(5, 100) / 2).max(4));
    let gop = (fps.max(24)).to_string();

    match encoder {
        ObsEncoder::NvencH264 => {
            cmd.args([
                "-c:v",
                "h264_nvenc",
                "-preset",
                "p1",
                "-tune",
                "ull",
                "-zerolatency",
                "1",
                "-pix_fmt",
                "yuv420p",
                "-b:v",
                &bitrate,
                "-maxrate",
                &bitrate,
                "-bufsize",
                &bufsize,
                "-g",
                &gop,
            ]);
        }
        ObsEncoder::NvencHevc => {
            cmd.args([
                "-c:v",
                "hevc_nvenc",
                "-preset",
                "p1",
                "-tune",
                "ull",
                "-zerolatency",
                "1",
                "-pix_fmt",
                "yuv420p",
                "-b:v",
                &bitrate,
                "-maxrate",
                &bitrate,
                "-bufsize",
                &bufsize,
                "-g",
                &gop,
            ]);
        }
        ObsEncoder::X264Cpu => {
            cmd.args([
                "-c:v",
                "libx264",
                "-preset",
                "ultrafast",
                "-tune",
                "zerolatency",
                "-pix_fmt",
                "yuv420p",
                "-b:v",
                &bitrate,
                "-maxrate",
                &bitrate,
                "-bufsize",
                &bufsize,
                "-g",
                &gop,
            ]);
        }
    }

    let srt_url = format!(
        "srt://127.0.0.1:{port}?mode=listener&latency=20000&transtype=live&pkt_size=1316"
    );
    cmd.args(["-f", "mpegts", &srt_url]);

    cmd.stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null());

    #[cfg(windows)]
    cmd.creation_flags(CREATE_NO_WINDOW);

    cmd.spawn()
        .context("No se pudo iniciar la salida OBS SRT con FFmpeg")
}
