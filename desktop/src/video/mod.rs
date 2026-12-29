pub mod decoder;
pub mod processor;

use decoder::DecodedFrame;
use parking_lot::RwLock;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Built-in 60 FPS studio test-pattern generator so users can immediately test
/// OpenCamo Studio's color grading, framing, OBS SRT output, Spout2, and Virtual Camera
/// on Windows even before sideloading the iOS app.
pub struct TestPatternGenerator {
    stop: Arc<AtomicBool>,
    pub latest_frame: Arc<RwLock<Option<DecodedFrame>>>,
}

impl TestPatternGenerator {
    pub fn start(width: u32, height: u32, fps: u32) -> Self {
        let stop = Arc::new(AtomicBool::new(false));
        let latest_frame = Arc::new(RwLock::new(None::<DecodedFrame>));

        let stop_bg = Arc::clone(&stop);
        let latest_bg = Arc::clone(&latest_frame);

        std::thread::Builder::new()
            .name("opencamo-test-pattern".to_string())
            .spawn(move || {
                let w = width.max(320);
                let h = height.max(180);
                let frame_interval = Duration::from_secs_f64(1.0 / (fps.max(1) as f64));
                let mut rgba = vec![0u8; (w as usize) * (h as usize) * 4];
                let mut seq = 0u64;
                let start = Instant::now();

                // SMPTE-inspired studio bars (top 68%)
                let bars: [[u8; 3]; 7] = [
                    [210, 210, 210], // White
                    [210, 210, 24],  // Yellow
                    [24, 210, 210],  // Cyan
                    [24, 210, 24],   // Green
                    [210, 24, 210],  // Magenta
                    [210, 24, 24],   // Red
                    [24, 24, 210],   // Blue
                ];

                while !stop_bg.load(Ordering::Relaxed) {
                    let tick_start = Instant::now();
                    let t = start.elapsed().as_secs_f32();
                    let sweep_x = ((t * 0.45).fract() * w as f32) as i32;
                    let pulse = ((t * 2.5).sin() * 0.5 + 0.5) * 40.0;

                    let split_y = (h * 68) / 100;
                    let bar_w = (w / 7).max(1);

                    for y in 0..h {
                        let row_off = (y as usize) * (w as usize) * 4;
                        let in_bars = y < split_y;
                        let grad_v = ((y as f32 / h as f32) * 255.0) as u8;

                        for x in 0..w {
                            let idx = row_off + (x as usize) * 4;
                            let (mut r, mut g, mut b) = if in_bars {
                                let bi = ((x / bar_w) as usize).min(6);
                                (bars[bi][0], bars[bi][1], bars[bi][2])
                            } else {
                                // Smooth gradient + skin-tone / studio shadow test band
                                let gx = ((x as f32 / w as f32) * 255.0) as u8;
                                (
                                    gx,
                                    ((gx as u16 + grad_v as u16) / 2) as u8,
                                    255u8.saturating_sub(gx / 2),
                                )
                            };

                            // Animated vertical motion sweep bar (great for testing 60fps smoothness!)
                            let dx = (x as i32 - sweep_x).abs();
                            if dx < 6 {
                                r = 255;
                                g = 255;
                                b = 255;
                            }

                            // Center framing crosshair
                            let cx = w / 2;
                            let cy = h / 2;
                            let on_cross = ((x as i32 - cx as i32).abs() <= 1
                                && (y as i32 - cy as i32).abs() < 40)
                                || ((y as i32 - cy as i32).abs() <= 1
                                    && (x as i32 - cx as i32).abs() < 40);
                            if on_cross {
                                r = (220.0 + pulse * 0.8).min(255.0) as u8;
                                g = 40;
                                b = 60;
                            }

                            rgba[idx] = r;
                            rgba[idx + 1] = g;
                            rgba[idx + 2] = b;
                            rgba[idx + 3] = 255;
                        }
                    }

                    seq += 1;
                    let mut slot = latest_bg.write();
                    match slot.as_mut() {
                        Some(existing)
                            if existing.width == w
                                && existing.height == h
                                && existing.rgba.len() == rgba.len() =>
                        {
                            existing.rgba.copy_from_slice(&rgba);
                            existing.seq = seq;
                        }
                        _ => {
                            *slot = Some(DecodedFrame {
                                width: w,
                                height: h,
                                seq,
                                rgba: rgba.clone(),
                            });
                        }
                    }

                    let spent = tick_start.elapsed();
                    if spent < frame_interval {
                        std::thread::sleep(frame_interval - spent);
                    }
                }
            })
            .ok();

        Self { stop, latest_frame }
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
