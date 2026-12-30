//! Minimalist Flat Windows 11 Theme matching Leo45hz's `Shorts Studio 4K` aesthetic:
//! - Unified flat dark surfaces (`#161618` base, `#1A1A1D` side inspector, `#111113` video stage)
//! - Zero nested card boxes — clean `1px` hairline dividers (`#2A2A30`) only
//! - Soft pastel lavender accent (`#C4A7FF`, hover `#D4BEFF`, dark ink `#1A112A`)
//! - Thin minimalist sliders with lavender progress fill and crisp pure-white circular thumb (`#FFFFFF`)

use eframe::egui::{
    self, pos2, vec2, Align, Color32, CornerRadius, FontData, FontDefinitions, FontFamily, FontId,
    Margin, Rect, Response, RichText, Sense, Stroke, StrokeKind, Ui, Vec2,
};
use std::ops::RangeInclusive;

// Exact palette tokens from Leo45hz/stream-studio-4k (Shorts Studio 4K)
pub const WIN_BG: Color32 = Color32::from_rgb(0x16, 0x16, 0x18); // #161618 Unified main surface
pub const WIN_PANEL: Color32 = Color32::from_rgb(0x1A, 0x1A, 0x1D); // #1A1A1D Subtle side panel
pub const WIN_DIVIDER: Color32 = Color32::from_rgb(0x2A, 0x2A, 0x30); // #2A2A30 1px hairline divider
pub const WIN_CONTROL: Color32 = Color32::from_rgb(0x25, 0x25, 0x2A); // #25252A Discreet secondary button
pub const WIN_CONTROL_HOV: Color32 = Color32::from_rgb(0x30, 0x30, 0x37); // #303037 Smooth hover
pub const WIN_INPUT: Color32 = Color32::from_rgb(0x1E, 0x1E, 0x22); // #1E1E22 Flat text input
pub const WIN_BORDER: Color32 = Color32::from_rgb(0x31, 0x31, 0x38); // #313138 Subtle control border
pub const WIN_CANVAS: Color32 = Color32::from_rgb(0x11, 0x11, 0x13); // #111113 Clean video stage

pub const WIN_TEXT: Color32 = Color32::from_rgb(0xEC, 0xEC, 0xEF); // #ECECEF Primary text
pub const WIN_TEXT_SEC: Color32 = Color32::from_rgb(0x9A, 0x9A, 0xA6); // #9A9AA6 Secondary text
pub const WIN_TEXT_MUTED: Color32 = Color32::from_rgb(0x6B, 0x6B, 0x76); // #6B6B76 Muted caption

pub const WIN_ACCENT: Color32 = Color32::from_rgb(0xC4, 0xA7, 0xFF); // #C4A7FF Pastel lavender
pub const WIN_ACCENT_HOV: Color32 = Color32::from_rgb(0xD4, 0xBE, 0xFF); // #D4BEFF
pub const WIN_ACCENT_TEXT: Color32 = Color32::from_rgb(0x1A, 0x11, 0x2A); // #1A112A

pub const WIN_OK: Color32 = Color32::from_rgb(0x6C, 0xCB, 0x5F); // #6CCB5F
pub const WIN_WARN: Color32 = Color32::from_rgb(0xF7, 0xB9, 0x55);
pub const WIN_ERR: Color32 = Color32::from_rgb(0xFF, 0x99, 0xA4); // #FF99A4

pub fn semibold() -> FontFamily {
    FontFamily::Name("semibold".into())
}

pub fn install_minimal_theme(ctx: &egui::Context) {
    let mut fonts = FontDefinitions::default();

    let reg = try_load_font(&mut fonts, "segoe_ui", "C:\\Windows\\Fonts\\segoeui.ttf");
    let sb = try_load_font(&mut fonts, "segoe_sb", "C:\\Windows\\Fonts\\seguisb.ttf");
    let sym = try_load_font(&mut fonts, "segoe_sym", "C:\\Windows\\Fonts\\seguisym.ttf");
    let mono = try_load_font(&mut fonts, "consolas", "C:\\Windows\\Fonts\\consola.ttf");

    if reg {
        if let Some(fam) = fonts.families.get_mut(&FontFamily::Proportional) {
            fam.insert(0, "segoe_ui".to_owned());
            if sym {
                fam.insert(1, "segoe_sym".to_owned());
            }
        }
    }

    let mut sb_fam = Vec::new();
    if sb {
        sb_fam.push("segoe_sb".to_owned());
    }
    if reg {
        sb_fam.push("segoe_ui".to_owned());
    }
    if sym {
        sb_fam.push("segoe_sym".to_owned());
    }
    if sb_fam.is_empty() {
        if let Some(def) = fonts.families.get(&FontFamily::Proportional) {
            sb_fam = def.clone();
        }
    }
    fonts.families.insert(semibold(), sb_fam);

    if mono {
        if let Some(fam) = fonts.families.get_mut(&FontFamily::Monospace) {
            fam.insert(0, "consolas".to_owned());
        }
    }
    ctx.set_fonts(fonts);

    let mut style = (*ctx.style()).clone();
    style.spacing.item_spacing = vec2(8.0, 8.0);
    style.spacing.button_padding = vec2(11.0, 5.0);
    style.spacing.window_margin = Margin::same(12);
    style.spacing.scroll = egui::style::ScrollStyle::floating();

    let mut v = egui::Visuals::dark();
    v.panel_fill = WIN_BG;
    v.window_fill = WIN_PANEL;
    v.faint_bg_color = WIN_INPUT;
    v.extreme_bg_color = WIN_INPUT;
    v.override_text_color = Some(WIN_TEXT);
    v.window_corner_radius = CornerRadius::same(6);
    v.menu_corner_radius = CornerRadius::same(6);
    v.window_stroke = Stroke::new(1.0_f32, WIN_BORDER);

    v.selection.bg_fill = WIN_ACCENT;
    v.selection.stroke = Stroke::new(1.0_f32, WIN_ACCENT_TEXT);

    v.widgets.noninteractive.bg_fill = WIN_PANEL;
    v.widgets.noninteractive.weak_bg_fill = WIN_PANEL;
    v.widgets.noninteractive.bg_stroke = Stroke::new(1.0_f32, WIN_DIVIDER);
    v.widgets.noninteractive.fg_stroke = Stroke::new(1.0_f32, WIN_TEXT_SEC);
    v.widgets.noninteractive.corner_radius = CornerRadius::same(6);

    v.widgets.inactive.bg_fill = WIN_CONTROL;
    v.widgets.inactive.weak_bg_fill = WIN_CONTROL;
    v.widgets.inactive.bg_stroke = Stroke::new(1.0_f32, WIN_BORDER);
    v.widgets.inactive.fg_stroke = Stroke::new(1.0_f32, WIN_TEXT);
    v.widgets.inactive.corner_radius = CornerRadius::same(6);

    v.widgets.hovered.bg_fill = WIN_CONTROL_HOV;
    v.widgets.hovered.weak_bg_fill = WIN_CONTROL_HOV;
    v.widgets.hovered.bg_stroke = Stroke::new(1.0_f32, WIN_ACCENT);
    v.widgets.hovered.fg_stroke = Stroke::new(1.0_f32, Color32::WHITE);
    v.widgets.hovered.corner_radius = CornerRadius::same(6);
    v.widgets.hovered.expansion = 0.0;

    v.widgets.active.bg_fill = WIN_CONTROL;
    v.widgets.active.weak_bg_fill = WIN_CONTROL;
    v.widgets.active.bg_stroke = Stroke::new(1.0_f32, WIN_ACCENT);
    v.widgets.active.fg_stroke = Stroke::new(1.0_f32, Color32::WHITE);
    v.widgets.active.corner_radius = CornerRadius::same(6);
    v.widgets.active.expansion = 0.0;

    v.widgets.open.bg_fill = WIN_CONTROL_HOV;
    v.widgets.open.weak_bg_fill = WIN_CONTROL_HOV;
    v.widgets.open.bg_stroke = Stroke::new(1.0_f32, WIN_ACCENT);
    v.widgets.open.fg_stroke = Stroke::new(1.0_f32, Color32::WHITE);
    v.widgets.open.corner_radius = CornerRadius::same(6);

    style.visuals = v;
    ctx.set_style(style);
}

fn try_load_font(fonts: &mut FontDefinitions, key: &str, path: &str) -> bool {
    let Ok(bytes) = std::fs::read(path) else {
        return false;
    };
    fonts
        .font_data
        .insert(key.to_owned(), std::sync::Arc::new(FontData::from_owned(bytes)));
    true
}

/// Applies exact Shorts Studio 4K DWM Window Chrome (`#161618` caption + `#2A2A2E` border + rounded corners).
#[cfg(windows)]
pub fn apply_win11_native_titlebar() {
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;

    type FindWindowWFn = unsafe extern "system" fn(*const u16, *const u16) -> *mut core::ffi::c_void;
    type DwmSetWindowAttributeFn = unsafe extern "system" fn(
        *mut core::ffi::c_void,
        u32,
        *const core::ffi::c_void,
        u32,
    ) -> i32;

    unsafe {
        let (Ok(user32), Ok(dwmapi)) = (
            libloading::Library::new("user32.dll"),
            libloading::Library::new("dwmapi.dll"),
        ) else {
            return;
        };
        let (Ok(find_window), Ok(dwm_set)): (
            Result<libloading::Symbol<FindWindowWFn>, _>,
            Result<libloading::Symbol<DwmSetWindowAttributeFn>, _>,
        ) = (
            user32.get(b"FindWindowW\0"),
            dwmapi.get(b"DwmSetWindowAttribute\0"),
        ) else {
            return;
        };

        let title: Vec<u16> = OsStr::new("OpenCamo Studio")
            .encode_wide()
            .chain(Some(0))
            .collect();
        let hwnd = find_window(std::ptr::null(), title.as_ptr());
        if hwnd.is_null() {
            return;
        }

        let dark: u32 = 1;
        let _ = dwm_set(hwnd, 20, &dark as *const u32 as *const _, 4);
        let round: u32 = 2;
        let _ = dwm_set(hwnd, 33, &round as *const u32 as *const _, 4);
        let border_bgr: u32 = 0x0030_2A2A;
        let _ = dwm_set(hwnd, 34, &border_bgr as *const u32 as *const _, 4);
        let caption_bgr: u32 = 0x0018_1616; // BGR for #161618
        let _ = dwm_set(hwnd, 35, &caption_bgr as *const u32 as *const _, 4);
    }
}

#[cfg(not(windows))]
pub fn apply_win11_native_titlebar() {}

/// Minimalist 1px horizontal hairline divider (no nested boxes!).
pub fn divider_h(ui: &mut Ui) {
    let w = ui.available_width();
    let (rect, _) = ui.allocate_exact_size(vec2(w, 9.0), Sense::hover());
    let y = rect.center().y;
    ui.painter().line_segment(
        [pos2(rect.left(), y), pos2(rect.right(), y)],
        Stroke::new(1.0_f32, WIN_DIVIDER),
    );
}

pub fn section_title(ui: &mut Ui, text: &str) {
    ui.label(
        RichText::new(text)
            .font(FontId::new(13.0, semibold()))
            .color(WIN_TEXT),
    );
}

/// Primary pastel lavender button (`#C4A7FF` fill, `#1A112A` semibold text, 6px radius).
pub fn accent_button(ui: &mut Ui, label: &str, size: Vec2) -> Response {
    let (rect, resp) = ui.allocate_exact_size(size, Sense::click());
    if ui.is_rect_visible(rect) {
        let fill = if resp.hovered() { WIN_ACCENT_HOV } else { WIN_ACCENT };
        ui.painter().rect_filled(rect, CornerRadius::same(6), fill);
        ui.painter().text(
            rect.center(),
            egui::Align2::CENTER_CENTER,
            label,
            FontId::new(12.5, semibold()),
            WIN_ACCENT_TEXT,
        );
    }
    resp
}

/// Discreet flat secondary button (`#25252A` fill, `#313138` 1px border, 6px radius).
pub fn flat_button(ui: &mut Ui, label: &str, active: bool) -> Response {
    let font = FontId::new(12.0, if active { semibold() } else { FontFamily::Proportional });
    let (fill, text_col, stroke) = if active {
        (WIN_ACCENT, WIN_ACCENT_TEXT, Stroke::NONE)
    } else {
        (WIN_CONTROL, WIN_TEXT, Stroke::new(1.0_f32, WIN_BORDER))
    };
    ui.add(
        egui::Button::new(RichText::new(label).font(font).color(text_col))
            .fill(fill)
            .stroke(stroke)
            .corner_radius(CornerRadius::same(6)),
    )
}

/// Header pill selector identical to `Shorts 9:16 | YouTube 16:9` in Shorts Studio 4K!
pub fn header_pill_toggle<T: PartialEq + Copy>(ui: &mut Ui, current: &mut T, val: T, label: &str) -> bool {
    let selected = *current == val;
    let resp = flat_button(ui, label, selected);
    if resp.clicked() && !selected {
        *current = val;
        true
    } else {
        false
    }
}

/// Recessed segmented bar matching `Automático | Manual y cola` in Shorts Studio 4K.
pub fn segmented_tabs<T: PartialEq + Copy>(ui: &mut Ui, current: &mut T, items: &[(T, &str)]) -> bool {
    let mut changed = false;
    let total_w = ui.available_width();
    let n = items.len().max(1) as f32;

    egui::Frame::NONE
        .fill(Color32::from_rgb(0x13, 0x13, 0x16))
        .stroke(Stroke::new(1.0_f32, WIN_DIVIDER))
        .corner_radius(CornerRadius::same(7))
        .inner_margin(Margin::same(3))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 3.0;
                let item_w = ((total_w - 6.0 - 3.0 * (n - 1.0)) / n).max(36.0);
                for &(v, lbl) in items {
                    let sel = *current == v;
                    let (rect, resp) = ui.allocate_exact_size(vec2(item_w, 24.0), Sense::click());
                    if resp.clicked() && !sel {
                        *current = v;
                        changed = true;
                    }
                    if ui.is_rect_visible(rect) {
                        if sel {
                            ui.painter().rect(
                                rect,
                                CornerRadius::same(5),
                                WIN_CONTROL_HOV,
                                Stroke::new(1.0_f32, WIN_BORDER),
                                StrokeKind::Inside,
                            );
                        } else if resp.hovered() {
                            ui.painter().rect_filled(rect, CornerRadius::same(5), WIN_INPUT);
                        }
                        ui.painter().text(
                            rect.center(),
                            egui::Align2::CENTER_CENTER,
                            lbl,
                            FontId::new(11.5, if sel { semibold() } else { FontFamily::Proportional }),
                            if sel { WIN_TEXT } else { WIN_TEXT_SEC },
                        );
                    }
                }
            });
        });
    changed
}

/// Inline horizontal slider matching `Mínimo ---●----- 1m 05s` in Shorts Studio 4K:
/// Muted label on left, thin 3px track (`#2E2E36` bg + `#C4A7FF` fill) + solid pure-white circle thumb (`#FFFFFF`),
/// and crisp value readout on the right!
pub fn inline_slider(
    ui: &mut Ui,
    label: &str,
    value_text: &str,
    value: &mut f32,
    range: RangeInclusive<f32>,
    logarithmic: bool,
) -> bool {
    let mut changed = false;
    let row_h = 22.0;

    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 8.0;
        // Left fixed-width label
        let (lbl_rect, _) = ui.allocate_exact_size(vec2(78.0, row_h), Sense::hover());
        ui.painter().text(
            pos2(lbl_rect.left(), lbl_rect.center().y),
            egui::Align2::LEFT_CENTER,
            label,
            FontId::proportional(11.5),
            WIN_TEXT_SEC,
        );

        // Right value width reservation
        let val_w = 54.0;
        let slider_w = (ui.available_width() - val_w - 8.0).max(60.0);
        let (s_rect, resp) = ui.allocate_exact_size(vec2(slider_w, row_h), Sense::click_and_drag());

        let min = *range.start();
        let max = *range.end();
        let pad = 6.0;
        let left = s_rect.left() + pad;
        let right = (s_rect.right() - pad).max(left + 1.0);

        let val_to_t = |v: f32| -> f32 {
            let c = v.clamp(min, max);
            if logarithmic && min > 0.0 && max > min {
                ((c.ln() - min.ln()) / (max.ln() - min.ln())).clamp(0.0, 1.0)
            } else {
                ((c - min) / (max - min).max(1e-6)).clamp(0.0, 1.0)
            }
        };
        let t_to_val = |t: f32| -> f32 {
            let tc = t.clamp(0.0, 1.0);
            if logarithmic && min > 0.0 && max > min {
                (min.ln() + tc * (max.ln() - min.ln())).exp()
            } else {
                min + tc * (max - min)
            }
        };

        if (resp.dragged() || resp.clicked()) && resp.interact_pointer_pos().is_some() {
            let px = resp.interact_pointer_pos().unwrap().x;
            let nv = t_to_val((px - left) / (right - left));
            if (*value - nv).abs() > 1e-5 {
                *value = nv;
                changed = true;
            }
        }

        if ui.is_rect_visible(s_rect) {
            let t = val_to_t(*value);
            let tx = egui::lerp(left..=right, t);
            let cy = s_rect.center().y;

            let bg_track = Rect::from_min_max(pos2(left, cy - 1.5), pos2(right, cy + 1.5));
            ui.painter()
                .rect_filled(bg_track, CornerRadius::same(2), Color32::from_rgb(0x32, 0x32, 0x3B));

            let fg_track = Rect::from_min_max(pos2(left, cy - 1.5), pos2(tx, cy + 1.5));
            ui.painter()
                .rect_filled(fg_track, CornerRadius::same(2), WIN_ACCENT);

            let r = if resp.hovered() || resp.dragged() { 6.2 } else { 5.2 };
            ui.painter().circle_filled(pos2(tx, cy), r, Color32::WHITE);
        }

        let (v_rect, _) = ui.allocate_exact_size(vec2(val_w, row_h), Sense::hover());
        ui.painter().text(
            pos2(v_rect.right(), v_rect.center().y),
            egui::Align2::RIGHT_CENTER,
            value_text,
            FontId::new(11.5, semibold()),
            WIN_ACCENT,
        );
    });

    changed
}

/// Minimalist toggle switch with pastel lavender active fill.
pub fn minimal_toggle_row(ui: &mut Ui, label: &str, sub: Option<&str>, on: &mut bool) -> bool {
    let mut changed = false;
    ui.horizontal(|ui| {
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 1.0;
            ui.label(RichText::new(label).size(12.0).color(WIN_TEXT));
            if let Some(s) = sub {
                ui.label(RichText::new(s).size(10.5).color(WIN_TEXT_MUTED));
            }
        });
        ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
            let (rect, resp) = ui.allocate_exact_size(vec2(36.0, 18.0), Sense::click());
            if resp.clicked() {
                *on = !*on;
                changed = true;
            }
            if ui.is_rect_visible(rect) {
                let anim = ui.ctx().animate_bool_responsive(resp.id, *on);
                let r = rect.height() * 0.5;
                let fill = if *on { WIN_ACCENT } else { WIN_CONTROL };
                let stroke = if *on {
                    Stroke::NONE
                } else {
                    Stroke::new(1.0_f32, WIN_BORDER)
                };
                ui.painter()
                    .rect(rect, CornerRadius::same(r as u8), fill, stroke, StrokeKind::Inside);
                let kx = egui::lerp((rect.left() + r)..=(rect.right() - r), anim);
                let kc = if *on { WIN_ACCENT_TEXT } else { WIN_TEXT_SEC };
                ui.painter().circle_filled(pos2(kx, rect.center().y), 5.2, kc);
            }
        });
    });
    changed
}

/// Small status dot + label matching `• NVENC GPU  • Whisper GPU` in Shorts Studio 4K top right!
pub fn status_dot_label(ui: &mut Ui, text: &str, dot_col: Color32, text_col: Color32) {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 5.0;
        let (r, _) = ui.allocate_exact_size(vec2(6.0, 14.0), Sense::hover());
        ui.painter().circle_filled(r.center(), 2.8, dot_col);
        ui.label(RichText::new(text).size(11.5).color(text_col));
    });
}
