use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Rotation {
    Deg0,
    Deg90,
    Deg180,
    Deg270,
}

impl Rotation {
    pub fn label(self) -> &'static str {
        match self {
            Self::Deg0 => "0°",
            Self::Deg90 => "90°",
            Self::Deg180 => "180°",
            Self::Deg270 => "270°",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ImageAdjustments {
    pub zoom: f32,       // 1.0 .. 4.0
    pub pan_x: f32,      // -1.0 .. 1.0
    pub pan_y: f32,      // -1.0 .. 1.0
    pub rotation: Rotation,
    pub flip_h: bool,
    pub flip_v: bool,

    // Color grading
    pub exposure: f32,    // -1.0 .. 1.0 (EV-like gain)
    pub contrast: f32,    // 0.5 .. 2.0 (1.0 = neutral)
    pub saturation: f32,  // 0.0 .. 2.0 (1.0 = neutral)
    pub temperature: f32, // -1.0 .. 1.0 (cool .. warm)
    pub tint: f32,        // -1.0 .. 1.0 (green .. magenta)
    pub gamma: f32,       // 0.5 .. 2.0 (1.0 = neutral)
    pub vignette: f32,    // 0.0 .. 1.0
}

impl Default for ImageAdjustments {
    fn default() -> Self {
        Self {
            zoom: 1.0,
            pan_x: 0.0,
            pan_y: 0.0,
            rotation: Rotation::Deg0,
            flip_h: false,
            flip_v: false,
            exposure: 0.0,
            contrast: 1.0,
            saturation: 1.0,
            temperature: 0.0,
            tint: 0.0,
            gamma: 1.0,
            vignette: 0.0,
        }
    }
}

impl ImageAdjustments {
    pub fn is_identity(&self) -> bool {
        (self.zoom - 1.0).abs() < 0.001
            && self.pan_x.abs() < 0.001
            && self.pan_y.abs() < 0.001
            && self.rotation == Rotation::Deg0
            && !self.flip_h
            && !self.flip_v
            && self.is_color_neutral()
    }

    pub fn is_color_neutral(&self) -> bool {
        self.exposure.abs() < 0.001
            && (self.contrast - 1.0).abs() < 0.001
            && (self.saturation - 1.0).abs() < 0.001
            && self.temperature.abs() < 0.001
            && self.tint.abs() < 0.001
            && (self.gamma - 1.0).abs() < 0.001
            && self.vignette.abs() < 0.001
    }

    pub fn preset_neutral() -> Self {
        Self::default()
    }

    pub fn preset_cinema_warm() -> Self {
        Self {
            exposure: 0.05,
            contrast: 1.12,
            saturation: 1.08,
            temperature: 0.14,
            tint: 0.03,
            gamma: 0.96,
            vignette: 0.22,
            ..Default::default()
        }
    }

    pub fn preset_clean_stream() -> Self {
        Self {
            exposure: 0.08,
            contrast: 1.06,
            saturation: 1.10,
            temperature: 0.04,
            tint: 0.0,
            gamma: 1.0,
            vignette: 0.08,
            ..Default::default()
        }
    }

    pub fn preset_moody_contrast() -> Self {
        Self {
            exposure: -0.05,
            contrast: 1.24,
            saturation: 0.90,
            temperature: -0.08,
            tint: 0.02,
            gamma: 0.92,
            vignette: 0.35,
            ..Default::default()
        }
    }

    pub fn preset_cool_tech() -> Self {
        Self {
            exposure: 0.04,
            contrast: 1.10,
            saturation: 1.05,
            temperature: -0.16,
            tint: -0.03,
            gamma: 1.0,
            vignette: 0.15,
            ..Default::default()
        }
    }
}

/// Fused single-pass processor: converts RGB24 (`3 bytes/px`) directly into RGBA8 (`out_buf`),
/// applying digital zoom, pan, flip, rotation, and studio color grading with ZERO extra allocations.
pub fn process_rgb24_to_rgba(
    src: &[u8],
    src_w: u32,
    src_h: u32,
    adj: &ImageAdjustments,
    out_buf: &mut Vec<u8>,
) -> (u32, u32) {
    let expected_rgb = (src_w as usize) * (src_h as usize) * 3;
    if src.len() < expected_rgb || src_w == 0 || src_h == 0 {
        return (src_w, src_h);
    }

    if adj.is_identity() {
        let pixels = (src_w as usize) * (src_h as usize);
        out_buf.resize(pixels * 4, 255);
        // Tight auto-vectorized RGB24 -> RGBA8 expansion
        for ((dst_px, src_px)) in out_buf.chunks_exact_mut(4).zip(src[..expected_rgb].chunks_exact(3)) {
            dst_px[0] = src_px[0];
            dst_px[1] = src_px[1];
            dst_px[2] = src_px[2];
            dst_px[3] = 255;
        }
        return (src_w, src_h);
    }

    let swap_dims = matches!(adj.rotation, Rotation::Deg90 | Rotation::Deg270);
    let (dst_w, dst_h) = if swap_dims {
        (src_h, src_w)
    } else {
        (src_w, src_h)
    };
    let dst_len = (dst_w as usize) * (dst_h as usize) * 4;
    out_buf.resize(dst_len, 255);

    let zoom = adj.zoom.clamp(1.0, 4.0);
    let inv_zoom = 1.0 / zoom;
    let max_offset = (1.0 - inv_zoom) * 0.5;
    let cx = 0.5 + adj.pan_x.clamp(-1.0, 1.0) * max_offset;
    let cy = 0.5 + adj.pan_y.clamp(-1.0, 1.0) * max_offset;

    let do_color = !adj.is_color_neutral();
    let exp_mult = 2.0_f32.powf(adj.exposure * 1.5);
    let contrast = adj.contrast;
    let sat = adj.saturation;
    let temp = adj.temperature * 0.18;
    let tint = adj.tint * 0.14;
    let inv_gamma = 1.0 / adj.gamma.clamp(0.4, 2.5);
    let use_gamma = (adj.gamma - 1.0).abs() >= 0.005;
    let vig_strength = adj.vignette.clamp(0.0, 1.0);

    let mut gamma_lut = [0u8; 256];
    if use_gamma {
        for (i, slot) in gamma_lut.iter_mut().enumerate() {
            let norm = (i as f32) / 255.0;
            *slot = (norm.powf(inv_gamma).clamp(0.0, 1.0) * 255.0) as u8;
        }
    }

    let sw_f = (src_w - 1) as f32;
    let sh_f = (src_h - 1) as f32;
    let dw_f = dst_w.max(1) as f32;
    let dh_f = dst_h.max(1) as f32;
    let sw_usize = src_w as usize;

    for y in 0..dst_h {
        let mut ny = (y as f32 + 0.5) / dh_f;
        if adj.flip_v {
            ny = 1.0 - ny;
        }
        let vy = (y as f32 / dh_f - 0.5) * 2.0;
        let vy2 = vy * vy;

        for x in 0..dst_w {
            let mut nx = (x as f32 + 0.5) / dw_f;
            if adj.flip_h {
                nx = 1.0 - nx;
            }

            let (rx, ry) = match adj.rotation {
                Rotation::Deg0 => (nx, ny),
                Rotation::Deg90 => (ny, 1.0 - nx),
                Rotation::Deg180 => (1.0 - nx, 1.0 - ny),
                Rotation::Deg270 => (1.0 - ny, nx),
            };

            let sx_norm = (cx + (rx - 0.5) * inv_zoom).clamp(0.0, 1.0);
            let sy_norm = (cy + (ry - 0.5) * inv_zoom).clamp(0.0, 1.0);

            let sx = (sx_norm * sw_f) as usize;
            let sy = (sy_norm * sh_f) as usize;
            let si = (sy * sw_usize + sx) * 3;
            let di = ((y as usize) * (dst_w as usize) + (x as usize)) * 4;

            if !do_color {
                out_buf[di] = src[si];
                out_buf[di + 1] = src[si + 1];
                out_buf[di + 2] = src[si + 2];
                out_buf[di + 3] = 255;
            } else {
                let mut r = (src[si] as f32) * (1.0 / 255.0) * exp_mult;
                let mut g = (src[si + 1] as f32) * (1.0 / 255.0) * exp_mult;
                let mut b = (src[si + 2] as f32) * (1.0 / 255.0) * exp_mult;

                r += temp + tint * 0.5;
                g -= tint;
                b -= temp - tint * 0.5;

                r = (r - 0.5) * contrast + 0.5;
                g = (g - 0.5) * contrast + 0.5;
                b = (b - 0.5) * contrast + 0.5;

                let luma = 0.2126 * r + 0.7152 * g + 0.0722 * b;
                r = luma + (r - luma) * sat;
                g = luma + (g - luma) * sat;
                b = luma + (b - luma) * sat;

                if vig_strength > 0.001 {
                    let vx = (x as f32 / dw_f - 0.5) * 2.0;
                    let dist2 = (vx * vx + vy2) * 0.5;
                    let factor = (1.0 - dist2 * vig_strength).clamp(0.15, 1.0);
                    r *= factor;
                    g *= factor;
                    b *= factor;
                }

                let mut ru = (r.clamp(0.0, 1.0) * 255.0) as u8;
                let mut gu = (g.clamp(0.0, 1.0) * 255.0) as u8;
                let mut bu = (b.clamp(0.0, 1.0) * 255.0) as u8;

                if use_gamma {
                    ru = gamma_lut[ru as usize];
                    gu = gamma_lut[gu as usize];
                    bu = gamma_lut[bu as usize];
                }

                out_buf[di] = ru;
                out_buf[di + 1] = gu;
                out_buf[di + 2] = bu;
                out_buf[di + 3] = 255;
            }
        }
    }

    (dst_w, dst_h)
}

/// Processes an RGBA8 frame in-place/into `out_buf` (retained for tests).
pub fn process_rgba_frame(
    src: &[u8],
    src_w: u32,
    src_h: u32,
    adj: &ImageAdjustments,
    out_buf: &mut Vec<u8>,
) -> (u32, u32) {
    let expected = (src_w as usize) * (src_h as usize) * 4;
    if src.len() < expected || src_w == 0 || src_h == 0 {
        return (src_w, src_h);
    }

    if adj.is_identity() {
        out_buf.resize(expected, 0);
        out_buf.copy_from_slice(&src[..expected]);
        return (src_w, src_h);
    }

    let swap_dims = matches!(adj.rotation, Rotation::Deg90 | Rotation::Deg270);
    let (dst_w, dst_h) = if swap_dims {
        (src_h, src_w)
    } else {
        (src_w, src_h)
    };
    let dst_len = (dst_w as usize) * (dst_h as usize) * 4;
    out_buf.resize(dst_len, 255);

    let zoom = adj.zoom.clamp(1.0, 4.0);
    let inv_zoom = 1.0 / zoom;
    let max_offset = (1.0 - inv_zoom) * 0.5;
    let cx = 0.5 + adj.pan_x.clamp(-1.0, 1.0) * max_offset;
    let cy = 0.5 + adj.pan_y.clamp(-1.0, 1.0) * max_offset;

    let do_color = !adj.is_color_neutral();
    let exp_mult = 2.0_f32.powf(adj.exposure * 1.5);
    let contrast = adj.contrast;
    let sat = adj.saturation;
    let temp = adj.temperature * 0.18;
    let tint = adj.tint * 0.14;
    let inv_gamma = 1.0 / adj.gamma.clamp(0.4, 2.5);
    let use_gamma = (adj.gamma - 1.0).abs() >= 0.005;
    let vig_strength = adj.vignette.clamp(0.0, 1.0);

    // Precompute gamma LUT for speed
    let mut gamma_lut = [0u8; 256];
    if use_gamma {
        for (i, slot) in gamma_lut.iter_mut().enumerate() {
            let norm = (i as f32) / 255.0;
            *slot = (norm.powf(inv_gamma).clamp(0.0, 1.0) * 255.0) as u8;
        }
    }

    let sw_f = (src_w - 1) as f32;
    let sh_f = (src_h - 1) as f32;
    let dw_f = dst_w.max(1) as f32;
    let dh_f = dst_h.max(1) as f32;
    let sw_usize = src_w as usize;

    for y in 0..dst_h {
        let mut ny = (y as f32 + 0.5) / dh_f;
        if adj.flip_v {
            ny = 1.0 - ny;
        }
        let vy = (y as f32 / dh_f - 0.5) * 2.0;
        let vy2 = vy * vy;

        for x in 0..dst_w {
            let mut nx = (x as f32 + 0.5) / dw_f;
            if adj.flip_h {
                nx = 1.0 - nx;
            }

            // Apply rotation mapping from dst normalized coords -> src normalized coords
            let (rx, ry) = match adj.rotation {
                Rotation::Deg0 => (nx, ny),
                Rotation::Deg90 => (ny, 1.0 - nx),
                Rotation::Deg180 => (1.0 - nx, 1.0 - ny),
                Rotation::Deg270 => (1.0 - ny, nx),
            };

            // Apply zoom & pan in source space
            let sx_norm = (cx + (rx - 0.5) * inv_zoom).clamp(0.0, 1.0);
            let sy_norm = (cy + (ry - 0.5) * inv_zoom).clamp(0.0, 1.0);

            let sx = (sx_norm * sw_f) as usize;
            let sy = (sy_norm * sh_f) as usize;
            let si = (sy * sw_usize + sx) * 4;
            let di = ((y as usize) * (dst_w as usize) + (x as usize)) * 4;

            if !do_color {
                out_buf[di] = src[si];
                out_buf[di + 1] = src[si + 1];
                out_buf[di + 2] = src[si + 2];
                out_buf[di + 3] = 255;
            } else {
                let mut r = (src[si] as f32) * (1.0 / 255.0);
                let mut g = (src[si + 1] as f32) * (1.0 / 255.0);
                let mut b = (src[si + 2] as f32) * (1.0 / 255.0);

                // Exposure
                r *= exp_mult;
                g *= exp_mult;
                b *= exp_mult;

                // White balance temp / tint
                r += temp + tint * 0.5;
                g -= tint;
                b -= temp - tint * 0.5;

                // Contrast around 0.5
                r = (r - 0.5) * contrast + 0.5;
                g = (g - 0.5) * contrast + 0.5;
                b = (b - 0.5) * contrast + 0.5;

                // Saturation (Rec.709 luma)
                let luma = 0.2126 * r + 0.7152 * g + 0.0722 * b;
                r = luma + (r - luma) * sat;
                g = luma + (g - luma) * sat;
                b = luma + (b - luma) * sat;

                // Vignette
                if vig_strength > 0.001 {
                    let vx = (x as f32 / dw_f - 0.5) * 2.0;
                    let dist2 = (vx * vx + vy2) * 0.5;
                    let factor = (1.0 - dist2 * vig_strength).clamp(0.15, 1.0);
                    r *= factor;
                    g *= factor;
                    b *= factor;
                }

                let mut ru = (r.clamp(0.0, 1.0) * 255.0) as u8;
                let mut gu = (g.clamp(0.0, 1.0) * 255.0) as u8;
                let mut bu = (b.clamp(0.0, 1.0) * 255.0) as u8;

                if use_gamma {
                    ru = gamma_lut[ru as usize];
                    gu = gamma_lut[gu as usize];
                    bu = gamma_lut[bu as usize];
                }

                out_buf[di] = ru;
                out_buf[di + 1] = gu;
                out_buf[di + 2] = bu;
                out_buf[di + 3] = 255;
            }
        }
    }

    (dst_w, dst_h)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fast_path_identity_and_rotation_dims() {
        let src = vec![120u8; 16 * 8 * 4];
        let mut out = Vec::new();
        let (w, h) = process_rgba_frame(&src, 16, 8, &ImageAdjustments::default(), &mut out);
        assert_eq!((w, h), (16, 8));
        assert_eq!(out.len(), 16 * 8 * 4);
        assert_eq!(out[0], 120);

        let mut rot = ImageAdjustments::preset_cinema_warm();
        rot.rotation = Rotation::Deg90;
        let (rw, rh) = process_rgba_frame(&src, 16, 8, &rot, &mut out);
        assert_eq!((rw, rh), (8, 16));
        assert_eq!(out.len(), 8 * 16 * 4);
    }
}
