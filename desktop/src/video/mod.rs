pub mod decoder;
pub mod processor;

use crate::output::obs_srt::ObsSrtOutput;
use crate::output::virtual_cam::VirtualCamOutput;
use crossbeam_channel::{bounded, Receiver, Sender};
use decoder::RawRgbFrame;
use parking_lot::{Mutex, RwLock};
use processor::{process_rgb24_to_rgba, ImageAdjustments};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

pub struct ReadyPreviewFrame {
    pub width: u32,
    pub height: u32,
    pub seq: u64,
    pub rgba: Vec<u8>,
}

/// Background zero-clone video processing & output worker.
/// Runs color grading, framing, Windows Virtual Camera shared-memory copies, and OBS SRT writes
/// completely OFF the `egui` UI thread!
pub struct VideoPipeline {
    pub frame_tx: Sender<RawRgbFrame>,
    pub recycle_rx: Receiver<Vec<u8>>,
    pub adjustments: Arc<RwLock<ImageAdjustments>>,
    pub virtual_cam: Arc<Mutex<Option<VirtualCamOutput>>>,
    pub obs_output: Arc<Mutex<Option<ObsSrtOutput>>>,
    pub latest_ui: Arc<Mutex<Option<ReadyPreviewFrame>>>,
    pub processed_fps: Arc<RwLock<f32>>,
    pub vcam_frames: Arc<AtomicU64>,
    stop: Arc<AtomicBool>,
}

impl VideoPipeline {
    pub fn start(
        initial_adj: ImageAdjustments,
        initial_vcam: Option<VirtualCamOutput>,
        egui_ctx: eframe::egui::Context,
    ) -> Self {
        // Capacity 1 ensures zero multi-frame queuing delay!
        let (frame_tx, frame_rx) = bounded::<RawRgbFrame>(1);
        let (recycle_tx, recycle_rx) = bounded::<Vec<u8>>(3);

        let adjustments = Arc::new(RwLock::new(initial_adj));
        let virtual_cam = Arc::new(Mutex::new(initial_vcam));
        let obs_output = Arc::new(Mutex::new(None::<ObsSrtOutput>));
        let latest_ui = Arc::new(Mutex::new(None::<ReadyPreviewFrame>));
        let processed_fps = Arc::new(RwLock::new(0.0_f32));
        let vcam_frames = Arc::new(AtomicU64::new(0));
        let stop = Arc::new(AtomicBool::new(false));

        let adj_bg = Arc::clone(&adjustments);
        let vcam_bg = Arc::clone(&virtual_cam);
        let obs_bg = Arc::clone(&obs_output);
        let ui_bg = Arc::clone(&latest_ui);
        let fps_bg = Arc::clone(&processed_fps);
        let vc_count_bg = Arc::clone(&vcam_frames);
        let stop_bg = Arc::clone(&stop);

        std::thread::Builder::new()
            .name("opencamo-video-worker".to_string())
            .spawn(move || {
                let mut work_rgba: Vec<u8> = Vec::with_capacity(1920 * 1080 * 4);
                let mut fps_count = 0u32;
                let mut fps_timer = Instant::now();

                while !stop_bg.load(Ordering::Relaxed) {
                    let raw = match frame_rx.recv_timeout(Duration::from_millis(100)) {
                        Ok(f) => f,
                        Err(crossbeam_channel::RecvTimeoutError::Timeout) => continue,
                        Err(crossbeam_channel::RecvTimeoutError::Disconnected) => break,
                    };

                    let adj = adj_bg.read().clone();
                    let (out_w, out_h) = process_rgb24_to_rgba(
                        &raw.rgb,
                        raw.width,
                        raw.height,
                        &adj,
                        &mut work_rgba,
                    );

                    // Return raw RGB24 buffer back to decoder pool (0 heap allocs!)
                    let _ = recycle_tx.try_send(raw.rgb);

                    // 1) Push directly to Windows Virtual Camera ("OpenCamo Studio") off UI thread
                    {
                        let mut vc_guard = vcam_bg.lock();
                        if let Some(ref mut vc) = *vc_guard {
                            vc.push_rgba(out_w, out_h, &work_rgba);
                            vc_count_bg.store(vc.frames_sent, Ordering::Relaxed);
                        }
                    }

                    // 2) Push to optional OBS SRT output
                    {
                        let obs_guard = obs_bg.lock();
                        if let Some(ref obs) = *obs_guard {
                            if obs.width == out_w && obs.height == out_h {
                                obs.push_rgba(&work_rgba);
                            }
                        }
                    }

                    // 3) Swap processed buffer into UI preview slot with buffer recycling (0 clones!)
                    {
                        let mut slot = ui_bg.lock();
                        match slot.take() {
                            Some(mut prev) => {
                                prev.width = out_w;
                                prev.height = out_h;
                                prev.seq = raw.seq;
                                std::mem::swap(&mut prev.rgba, &mut work_rgba);
                                *slot = Some(prev);
                            }
                            None => {
                                let mut fresh = Vec::with_capacity(work_rgba.len());
                                std::mem::swap(&mut fresh, &mut work_rgba);
                                *slot = Some(ReadyPreviewFrame {
                                    width: out_w,
                                    height: out_h,
                                    seq: raw.seq,
                                    rgba: fresh,
                                });
                            }
                        }
                    }

                    egui_ctx.request_repaint();

                    fps_count += 1;
                    let elapsed = fps_timer.elapsed().as_secs_f32();
                    if elapsed >= 1.0 {
                        *fps_bg.write() = fps_count as f32 / elapsed;
                        fps_count = 0;
                        fps_timer = Instant::now();
                    }
                }
            })
            .ok();

        Self {
            frame_tx,
            recycle_rx,
            adjustments,
            virtual_cam,
            obs_output,
            latest_ui,
            processed_fps,
            vcam_frames,
            stop,
        }
    }
}

impl Drop for VideoPipeline {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

/// Built-in 60 FPS studio test-pattern generator pushing RGB24 into `VideoPipeline`.
pub struct TestPatternGenerator {
    stop: Arc<AtomicBool>,
}

impl TestPatternGenerator {
    pub fn start(
        width: u32,
        height: u32,
        fps: u32,
        frame_tx: Sender<RawRgbFrame>,
        recycle_rx: Receiver<Vec<u8>>,
    ) -> Self {
        let stop = Arc::new(AtomicBool::new(false));
        let stop_bg = Arc::clone(&stop);

        std::thread::Builder::new()
            .name("opencamo-test-pattern".to_string())
            .spawn(move || {
                let w = width.max(320);
                let h = height.max(180);
                let frame_bytes = (w as usize) * (h as usize) * 3;
                let frame_interval = Duration::from_secs_f64(1.0 / (fps.max(1) as f64));
                let mut seq = 0u64;
                let start = Instant::now();

                let bars: [[u8; 3]; 7] = [
                    [210, 210, 210],
                    [210, 210, 24],
                    [24, 210, 210],
                    [24, 210, 24],
                    [210, 24, 210],
                    [210, 24, 24],
                    [24, 24, 210],
                ];

                while !stop_bg.load(Ordering::Relaxed) {
                    let tick_start = Instant::now();
                    let t = start.elapsed().as_secs_f32();
                    let sweep_x = ((t * 0.45).fract() * w as f32) as i32;

                    let mut rgb = recycle_rx
                        .try_recv()
                        .unwrap_or_else(|_| Vec::with_capacity(frame_bytes));
                    if rgb.len() != frame_bytes {
                        rgb.resize(frame_bytes, 0);
                    }

                    let split_y = (h * 68) / 100;
                    let bar_w = (w / 7).max(1);

                    for y in 0..h {
                        let row_off = (y as usize) * (w as usize) * 3;
                        let in_bars = y < split_y;
                        let grad_v = ((y as f32 / h as f32) * 255.0) as u8;

                        for x in 0..w {
                            let idx = row_off + (x as usize) * 3;
                            let (mut r, mut g, mut b) = if in_bars {
                                let bi = ((x / bar_w) as usize).min(6);
                                (bars[bi][0], bars[bi][1], bars[bi][2])
                            } else {
                                let gx = ((x as f32 / w as f32) * 255.0) as u8;
                                (
                                    gx,
                                    ((gx as u16 + grad_v as u16) / 2) as u8,
                                    255u8.saturating_sub(gx / 2),
                                )
                            };

                            if (x as i32 - sweep_x).abs() < 6 {
                                r = 255;
                                g = 255;
                                b = 255;
                            }

                            rgb[idx] = r;
                            rgb[idx + 1] = g;
                            rgb[idx + 2] = b;
                        }
                    }

                    seq += 1;
                    let _ = frame_tx.try_send(RawRgbFrame {
                        width: w,
                        height: h,
                        seq,
                        rgb,
                    });

                    let spent = tick_start.elapsed();
                    if spent < frame_interval {
                        std::thread::sleep(frame_interval - spent);
                    }
                }
            })
            .ok();

        Self { stop }
    }

    pub fn stop(&self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

impl Drop for TestPatternGenerator {
    fn drop(&mut self) {
        self.stop();
    }
}
