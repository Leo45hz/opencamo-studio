use eframe::egui::{
    self, pos2, vec2, Align, Color32, CornerRadius, FontData, FontDefinitions, FontFamily, FontId,
    Margin, Rect, Response, RichText, Sense, Stroke, StrokeKind, Ui, Vec2,
};
use std::ops::RangeInclusive;

// Official Windows 11 Dark Mode Fluent Design color tokens
pub const BG_MICA: Color32 = Color32::from_rgb(32, 32, 32); // #202020
pub const BG_SIDEBAR: Color32 = Color32::from_rgb(37, 37, 37); // #252525
pub const BG_CARD: Color32 = Color32::from_rgb(45, 45, 45); // #2D2D2D
pub const BG_CONTROL: Color32 = Color32::from_rgb(56, 56, 56); // #383838
pub const BG_CONTROL_HOVER: Color32 = Color32::from_rgb(66, 66, 66); // #424242
pub const BG_CONTROL_ACTIVE: Color32 = Color32::from_rgb(48, 48, 48); // #303030
pub const BG_WELL: Color32 = Color32::from_rgb(24, 24, 24); // #181818
pub const BG_STAGE: Color32 = Color32::from_rgb(18, 18, 18); // #121212

pub const BORDER_SUBTLE: Color32 = Color32::from_rgba_premultiplied(255, 255, 255, 16);
pub const BORDER_CONTROL: Color32 = Color32::from_rgba_premultiplied(255, 255, 255, 26);

pub const ACCENT: Color32 = Color32::from_rgb(96, 205, 255); // #60CDFF Win11 Dark Accent
pub const ACCENT_HOVER: Color32 = Color32::from_rgb(120, 215, 255);
pub const ACCENT_PRESSED: Color32 = Color32::from_rgb(76, 194, 255);
pub const ACCENT_TEXT: Color32 = Color32::from_rgb(12, 12, 12);

pub const TEXT_PRIMARY: Color32 = Color32::from_rgb(244, 244, 244);
pub const TEXT_SECONDARY: Color32 = Color32::from_rgb(198, 198, 198);
pub const TEXT_TERTIARY: Color32 = Color32::from_rgb(142, 142, 142);

pub const SUCCESS: Color32 = Color32::from_rgb(108, 203, 95); // #6CCB5F
pub const WARNING: Color32 = Color32::from_rgb(247, 185, 85);
pub const DANGER: Color32 = Color32::from_rgb(255, 153, 164);

pub fn semibold_family() -> FontFamily {
    FontFamily::Name("semibold".into())
}

pub fn text_title(text: impl Into<String>) -> RichText {
    RichText::new(text)
        .font(FontId::new(14.0, semibold_family()))
        .color(TEXT_PRIMARY)
}

pub fn text_card_header(text: impl Into<String>) -> RichText {
    RichText::new(text)
        .font(FontId::new(13.0, semibold_family()))
        .color(TEXT_PRIMARY)
}

pub fn text_caption(text: impl Into<String>) -> RichText {
    RichText::new(text).size(11.5).color(TEXT_TERTIARY)
}

/// Loads native Windows 11 Segoe UI fonts and configures Fluent Design visuals & spacing.
pub fn install_win11_theme(ctx: &egui::Context) {
    let mut fonts = FontDefinitions::default();

    let regular_loaded = try_load_system_font(&mut fonts, "segoe_ui", "C:\\Windows\\Fonts\\segoeui.ttf");
    let semibold_loaded = try_load_system_font(&mut fonts, "segoe_ui_sb", "C:\\Windows\\Fonts\\seguisb.ttf");
    let sym_loaded = try_load_system_font(&mut fonts, "segoe_sym", "C:\\Windows\\Fonts\\seguisym.ttf");
    let mono_loaded = try_load_system_font(&mut fonts, "consolas", "C:\\Windows\\Fonts\\consola.ttf");

    if regular_loaded {
        if let Some(fam) = fonts.families.get_mut(&FontFamily::Proportional) {
            fam.insert(0, "segoe_ui".to_owned());
            if sym_loaded {
                fam.insert(1, "segoe_sym".to_owned());
            }
        }
    }

    let mut sb_list = Vec::new();
    if semibold_loaded {
        sb_list.push("segoe_ui_sb".to_owned());
    }
    if regular_loaded {
        sb_list.push("segoe_ui".to_owned());
    }
    if sym_loaded {
        sb_list.push("segoe_sym".to_owned());
    }
    if sb_list.is_empty() {
        if let Some(default_prop) = fonts.families.get(&FontFamily::Proportional) {
            sb_list = default_prop.clone();
        }
    }
    fonts.families.insert(semibold_family(), sb_list);

    if mono_loaded {
        if let Some(fam) = fonts.families.get_mut(&FontFamily::Monospace) {
            fam.insert(0, "consolas".to_owned());
        }
    }

    ctx.set_fonts(fonts);

    let mut style = (*ctx.style()).clone();
    style.spacing.item_spacing = vec2(8.0, 8.0);
    style.spacing.button_padding = vec2(12.0, 6.0);
    style.spacing.window_margin = Margin::same(12);
    style.spacing.combo_height = 220.0;
    style.spacing.scroll = egui::style::ScrollStyle::floating();

    let mut visuals = egui::Visuals::dark();
    visuals.panel_fill = BG_MICA;
    visuals.window_fill = BG_CARD;
    visuals.faint_bg_color = BG_WELL;
    visuals.extreme_bg_color = BG_WELL;
    visuals.override_text_color = Some(TEXT_PRIMARY);
    visuals.window_corner_radius = CornerRadius::same(8);
    visuals.menu_corner_radius = CornerRadius::same(8);
    visuals.window_stroke = Stroke::new(1.0_f32, BORDER_CONTROL);
    visuals.popup_shadow = egui::epaint::Shadow {
        offset: [0, 6],
        blur: 18,
        spread: 0,
        color: Color32::from_black_alpha(120),
    };

    visuals.selection.bg_fill = ACCENT;
    visuals.selection.stroke = Stroke::new(1.0_f32, ACCENT);

    visuals.widgets.noninteractive.bg_fill = BG_CARD;
    visuals.widgets.noninteractive.weak_bg_fill = BG_CARD;
    visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0_f32, BORDER_SUBTLE);
    visuals.widgets.noninteractive.fg_stroke = Stroke::new(1.0_f32, TEXT_SECONDARY);
    visuals.widgets.noninteractive.corner_radius = CornerRadius::same(6);

    visuals.widgets.inactive.bg_fill = BG_CONTROL;
    visuals.widgets.inactive.weak_bg_fill = BG_CONTROL;
    visuals.widgets.inactive.bg_stroke = Stroke::new(1.0_f32, BORDER_CONTROL);
    visuals.widgets.inactive.fg_stroke = Stroke::new(1.0_f32, TEXT_PRIMARY);
    visuals.widgets.inactive.corner_radius = CornerRadius::same(5);

    visuals.widgets.hovered.bg_fill = BG_CONTROL_HOVER;
    visuals.widgets.hovered.weak_bg_fill = BG_CONTROL_HOVER;
    visuals.widgets.hovered.bg_stroke = Stroke::new(1.0_f32, Color32::from_rgba_premultiplied(255, 255, 255, 42));
    visuals.widgets.hovered.fg_stroke = Stroke::new(1.0_f32, Color32::WHITE);
    visuals.widgets.hovered.corner_radius = CornerRadius::same(5);
    visuals.widgets.hovered.expansion = 0.0;

    visuals.widgets.active.bg_fill = BG_CONTROL_ACTIVE;
    visuals.widgets.active.weak_bg_fill = BG_CONTROL_ACTIVE;
    visuals.widgets.active.bg_stroke = Stroke::new(1.0_f32, ACCENT);
    visuals.widgets.active.fg_stroke = Stroke::new(1.0_f32, Color32::WHITE);
    visuals.widgets.active.corner_radius = CornerRadius::same(5);
    visuals.widgets.active.expansion = 0.0;

    visuals.widgets.open.bg_fill = BG_CONTROL_HOVER;
    visuals.widgets.open.weak_bg_fill = BG_CONTROL_HOVER;
    visuals.widgets.open.bg_stroke = Stroke::new(1.0_f32, ACCENT);
    visuals.widgets.open.fg_stroke = Stroke::new(1.0_f32, Color32::WHITE);
    visuals.widgets.open.corner_radius = CornerRadius::same(5);

    style.visuals = visuals;
    ctx.set_style(style);
}

/// Applies native Windows 11 DWM styling (immersive dark titlebar, seamless #202020 caption color,
/// and rounded corners) to the OpenCamo Studio HWND.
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
        let Ok(user32) = libloading::Library::new("user32.dll") else {
            return;
        };
        let Ok(dwmapi) = libloading::Library::new("dwmapi.dll") else {
            return;
        };
        let Ok(find_window): Result<libloading::Symbol<FindWindowWFn>, _> =
            user32.get(b"FindWindowW\0")
        else {
            return;
        };
        let Ok(dwm_set): Result<libloading::Symbol<DwmSetWindowAttributeFn>, _> =
            dwmapi.get(b"DwmSetWindowAttribute\0")
        else {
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

        // DWMWA_USE_IMMERSIVE_DARK_MODE (20) = TRUE
        let dark: u32 = 1;
        let _ = dwm_set(hwnd, 20, &dark as *const u32 as *const _, 4);

        // DWMWA_WINDOW_CORNER_PREFERENCE (33) = DWMWCP_ROUND (2)
        let round: u32 = 2;
        let _ = dwm_set(hwnd, 33, &round as *const u32 as *const _, 4);

        // DWMWA_CAPTION_COLOR (35) = 0x00202020 (BGR for #202020 BG_MICA)
        let caption_bgr: u32 = 0x0020_2020;
        let _ = dwm_set(hwnd, 35, &caption_bgr as *const u32 as *const _, 4);

        // DWMWA_TEXT_COLOR (36) = 0x00F4F4F4 (crisp light caption text)
        let text_bgr: u32 = 0x00F4_F4F4;
        let _ = dwm_set(hwnd, 36, &text_bgr as *const u32 as *const _, 4);
    }
}

#[cfg(not(windows))]
pub fn apply_win11_native_titlebar() {}

fn try_load_system_font(fonts: &mut FontDefinitions, key: &str, path: &str) -> bool {
    let Ok(bytes) = std::fs::read(path) else {
        return false;
    };
    fonts
        .font_data
        .insert(key.to_owned(), std::sync::Arc::new(FontData::from_owned(bytes)));
    true
}

/// Elevated Windows 11 Settings-style card (`#2D2D2D`, 8px rounded corners, subtle hairline stroke).
pub fn win11_card(ui: &mut Ui, add_contents: impl FnOnce(&mut Ui)) {
    egui::Frame::NONE
        .fill(BG_CARD)
        .stroke(Stroke::new(1.0_f32, BORDER_SUBTLE))
        .corner_radius(CornerRadius::same(8))
        .inner_margin(Margin::same(12))
        .show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            add_contents(ui);
        });
}

/// Official Windows 11 Accent Filled Button (`#60CDFF` with crisp dark text).
pub fn win11_accent_button(ui: &mut Ui, label: &str) -> Response {
    let desired = vec2(ui.available_width().min(130.0).max(88.0), 30.0);
    win11_accent_button_sized(ui, label, desired)
}

pub fn win11_accent_button_sized(ui: &mut Ui, label: &str, size: Vec2) -> Response {
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    if ui.is_rect_visible(rect) {
        let fill = if response.is_pointer_button_down_on() {
            ACCENT_PRESSED
        } else if response.hovered() {
            ACCENT_HOVER
        } else {
            ACCENT
        };
        ui.painter().rect_filled(rect, CornerRadius::same(5), fill);
        ui.painter().text(
            rect.center(),
            egui::Align2::CENTER_CENTER,
            label,
            FontId::new(12.5, semibold_family()),
            ACCENT_TEXT,
        );
    }
    response
}

/// Authentic Windows 11 ToggleSwitch with animated knob and hover expansion.
pub fn win11_toggle(ui: &mut Ui, on: &mut bool) -> Response {
    let desired_size = vec2(40.0, 20.0);
    let (rect, mut response) = ui.allocate_exact_size(desired_size, Sense::click());
    if response.clicked() {
        *on = !*on;
        response.mark_changed();
    }

    if ui.is_rect_visible(rect) {
        let how_on = ui.ctx().animate_bool_responsive(response.id, *on);
        let radius = rect.height() * 0.5;

        let track_fill = if *on {
            if response.hovered() {
                ACCENT_HOVER
            } else {
                ACCENT
            }
        } else if response.hovered() {
            Color32::from_rgb(52, 52, 52)
        } else {
            Color32::from_rgb(38, 38, 38)
        };

        let track_stroke = if *on {
            Stroke::NONE
        } else {
            Stroke::new(1.0_f32, Color32::from_rgb(154, 154, 154))
        };

        ui.painter().rect(
            rect,
            CornerRadius::same(radius as u8),
            track_fill,
            track_stroke,
            StrokeKind::Inside,
        );

        let knob_x = egui::lerp((rect.left() + radius)..=(rect.right() - radius), how_on);
        let knob_r = if response.hovered() { 6.6 } else { 5.8 };
        let knob_color = if *on {
            ACCENT_TEXT
        } else {
            Color32::from_rgb(208, 208, 208)
        };

        ui.painter()
            .circle_filled(pos2(knob_x, rect.center().y), knob_r, knob_color);
    }

    response
}

/// Full-width Windows 11 Settings toggle row (title + optional caption on left, switch on right).
pub fn win11_toggle_row(ui: &mut Ui, title: &str, subtitle: Option<&str>, on: &mut bool) -> bool {
    let mut changed = false;
    ui.horizontal(|ui| {
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 1.0;
            ui.label(RichText::new(title).size(12.5).color(TEXT_PRIMARY));
            if let Some(sub) = subtitle {
                ui.label(RichText::new(sub).size(11.0).color(TEXT_TERTIARY));
            }
        });
        ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
            if win11_toggle(ui, on).changed() {
                changed = true;
            }
        });
    });
    changed
}

/// Windows 11 Segmented Pill / Navigation Pivot control with active bottom accent bar.
pub fn win11_segmented<T: PartialEq + Copy>(
    ui: &mut Ui,
    current: &mut T,
    options: &[(T, &str)],
) -> bool {
    let mut changed = false;
    let total_w = ui.available_width();
    let count = options.len().max(1) as f32;
    let seg_h = 30.0;

    egui::Frame::NONE
        .fill(BG_WELL)
        .stroke(Stroke::new(1.0_f32, BORDER_SUBTLE))
        .corner_radius(CornerRadius::same(7))
        .inner_margin(Margin::same(3))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 3.0;
                let item_w = ((total_w - 6.0 - 3.0 * (count - 1.0)) / count).max(40.0);

                for &(val, label) in options {
                    let selected = *current == val;
                    let (rect, resp) = ui.allocate_exact_size(vec2(item_w, seg_h - 6.0), Sense::click());
                    if resp.clicked() && !selected {
                        *current = val;
                        changed = true;
                    }

                    if ui.is_rect_visible(rect) {
                        if selected {
                            ui.painter()
                                .rect_filled(rect, CornerRadius::same(5), BG_CONTROL);
                            // Signature Windows 11 bottom accent pill indicator
                            let bar_w = (rect.width() * 0.42).clamp(16.0, 34.0);
                            let bar_rect = Rect::from_center_size(
                                pos2(rect.center().x, rect.bottom() - 2.0),
                                vec2(bar_w, 2.5),
                            );
                            ui.painter()
                                .rect_filled(bar_rect, CornerRadius::same(2), ACCENT);
                        } else if resp.hovered() {
                            ui.painter().rect_filled(
                                rect,
                                CornerRadius::same(5),
                                Color32::from_rgba_premultiplied(255, 255, 255, 10),
                            );
                        }

                        let text_color = if selected {
                            TEXT_PRIMARY
                        } else if resp.hovered() {
                            TEXT_PRIMARY
                        } else {
                            TEXT_SECONDARY
                        };
                        let font = if selected {
                            FontId::new(12.0, semibold_family())
                        } else {
                            FontId::proportional(12.0)
                        };
                        ui.painter().text(
                            rect.center() - vec2(0.0, if selected { 0.5 } else { 0.0 }),
                            egui::Align2::CENTER_CENTER,
                            label,
                            font,
                            text_color,
                        );
                    }
                }
            });
        });
    changed
}

/// Sleek Windows 11 Fluent Slider: label on left, formatted readout on right, thin accent track + circular thumb.
pub fn win11_slider(
    ui: &mut Ui,
    label: &str,
    value_display: &str,
    value: &mut f32,
    range: RangeInclusive<f32>,
    logarithmic: bool,
) -> bool {
    let mut changed = false;

    ui.vertical(|ui| {
        ui.spacing_mut().item_spacing.y = 3.0;
        ui.horizontal(|ui| {
            ui.label(RichText::new(label).size(12.0).color(TEXT_SECONDARY));
            ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                ui.label(
                    RichText::new(value_display)
                        .monospace()
                        .size(11.5)
                        .color(TEXT_PRIMARY),
                );
            });
        });

        let track_h = 20.0;
        let width = ui.available_width();
        let (rect, response) = ui.allocate_exact_size(vec2(width, track_h), Sense::click_and_drag());

        let min = *range.start();
        let max = *range.end();
        let pad = 8.0;
        let usable_left = rect.left() + pad;
        let usable_right = (rect.right() - pad).max(usable_left + 1.0);

        let value_to_t = |v: f32| -> f32 {
            let clamped = v.clamp(min, max);
            if logarithmic && min > 0.0 && max > min {
                ((clamped.ln() - min.ln()) / (max.ln() - min.ln())).clamp(0.0, 1.0)
            } else {
                ((clamped - min) / (max - min).max(1e-6)).clamp(0.0, 1.0)
            }
        };

        let t_to_value = |t: f32| -> f32 {
            let tc = t.clamp(0.0, 1.0);
            if logarithmic && min > 0.0 && max > min {
                (min.ln() + tc * (max.ln() - min.ln())).exp()
            } else {
                min + tc * (max - min)
            }
        };

        if (response.dragged() || response.clicked()) && response.interact_pointer_pos().is_some() {
            let px = response.interact_pointer_pos().unwrap().x;
            let t = (px - usable_left) / (usable_right - usable_left);
            let new_val = t_to_value(t);
            if (*value - new_val).abs() > 1e-5 {
                *value = new_val;
                changed = true;
            }
        }

        if ui.is_rect_visible(rect) {
            let t = value_to_t(*value);
            let thumb_x = egui::lerp(usable_left..=usable_right, t);
            let cy = rect.center().y;

            // Inactive track
            let full_track = Rect::from_min_max(pos2(usable_left, cy - 2.0), pos2(usable_right, cy + 2.0));
            ui.painter()
                .rect_filled(full_track, CornerRadius::same(2), Color32::from_rgb(82, 82, 82));

            // Active accent fill
            let active_track = Rect::from_min_max(pos2(usable_left, cy - 2.0), pos2(thumb_x, cy + 2.0));
            ui.painter()
                .rect_filled(active_track, CornerRadius::same(2), ACCENT);

            // Signature Windows 11 dual-layer circular thumb
            let outer_r = 8.5;
            let inner_r = if response.dragged() {
                4.0
            } else if response.hovered() {
                5.8
            } else {
                4.8
            };
            ui.painter().circle(
                pos2(thumb_x, cy),
                outer_r,
                Color32::from_rgb(66, 66, 66),
                Stroke::new(1.0_f32, Color32::from_rgba_premultiplied(255, 255, 255, 35)),
            );
            ui.painter().circle_filled(pos2(thumb_x, cy), inner_r, ACCENT);
        }
    });

    changed
}

/// Subtle translucent Windows 11 status pill with colored status dot.
pub fn win11_status_badge(ui: &mut Ui, text: &str, dot_color: Color32) {
    egui::Frame::NONE
        .fill(Color32::from_rgba_unmultiplied(45, 45, 45, 220))
        .stroke(Stroke::new(1.0_f32, BORDER_CONTROL))
        .corner_radius(CornerRadius::same(12))
        .inner_margin(Margin::symmetric(10, 4))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                let (dot_rect, _) = ui.allocate_exact_size(vec2(8.0, 8.0), Sense::hover());
                ui.painter().circle_filled(dot_rect.center(), 4.0, dot_color);
                ui.label(
                    RichText::new(text)
                        .font(FontId::new(11.5, semibold_family()))
                        .color(TEXT_PRIMARY),
                );
            });
        });
}

/// Clean translucent Acrylic floating button for the video preview dock.
pub fn win11_dock_chip(ui: &mut Ui, label: &str, active: bool) -> bool {
    let text_color = if active { ACCENT_TEXT } else { TEXT_PRIMARY };
    let fill = if active {
        ACCENT
    } else {
        Color32::from_rgba_unmultiplied(54, 54, 54, 215)
    };
    let stroke = if active {
        Stroke::NONE
    } else {
        Stroke::new(1.0_f32, BORDER_CONTROL)
    };

    let btn = egui::Button::new(
        RichText::new(label)
            .font(FontId::new(
                12.0,
                if active {
                    semibold_family()
                } else {
                    FontFamily::Proportional
                },
            ))
            .color(text_color),
    )
    .fill(fill)
    .stroke(stroke)
    .corner_radius(CornerRadius::same(14));

    ui.add(btn).clicked()
}
