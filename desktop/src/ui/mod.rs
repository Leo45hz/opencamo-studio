mod fluent;

use crate::net::{ConnectionTarget, LinkStats, StreamClient, WifiDiscovery};
use crate::output::obs_srt::{ObsEncoder, ObsSrtOutput};
use crate::output::virtual_cam::{
    install_opencamo_webcam_driver, is_virtual_cam_driver_installed,
    uninstall_opencamo_webcam_driver, VirtualCamOutput,
};
use crate::protocol::{CameraControlCommand, DeviceTelemetry, VideoCodec, DEFAULT_TCP_PORT};
use crate::usb::UsbMonitor;
use crate::video::decoder::{probe_ffmpeg, HwAccelMode, VideoDecoder};
use crate::video::processor::{process_rgba_frame, ImageAdjustments, Rotation};
use crate::video::TestPatternGenerator;
use crossbeam_channel::bounded;
use eframe::egui::{
    self, Align, Color32, ColorImage, CornerRadius, FontId, Margin, Rect, RichText, Stroke,
    StrokeKind, TextureHandle, TextureOptions, Vec2,
};
use fluent::*;
use parking_lot::RwLock;
use std::sync::Arc;
use std::time::Instant;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RightTab {
    Camera,
    ManualPro,
    ColorFraming,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ConnectTab {
    Usb,
    Wifi,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ResolutionPreset {
    Hd720,
    Fhd1080,
    Uhd4k,
}

impl ResolutionPreset {
    fn dims(self) -> (u32, u32) {
        match self {
            Self::Hd720 => (1280, 720),
            Self::Fhd1080 => (1920, 1080),
            Self::Uhd4k => (3840, 2160),
        }
    }

    fn short_label(self) -> &'static str {
        match self {
            Self::Hd720 => "720p",
            Self::Fhd1080 => "1080p",
            Self::Uhd4k => "4K UHD",
        }
    }
}

pub struct OpenCamoApp {
    // Discovery & connection
    usb_monitor: UsbMonitor,
    wifi_discovery: WifiDiscovery,
    connect_tab: ConnectTab,
    manual_ip: String,
    client: Option<StreamClient>,
    telemetry: Arc<RwLock<DeviceTelemetry>>,
    link_stats: Arc<RwLock<LinkStats>>,

    // Video decode / synthetic source
    decoder: Option<VideoDecoder>,
    test_gen: Option<TestPatternGenerator>,
    test_mode_active: bool,
    hwaccel: HwAccelMode,
    ffmpeg_version: Option<String>,
    last_frame_seq: u64,
    processed_rgba: Vec<u8>,
    processed_dims: (u32, u32),
    preview_texture: Option<TextureHandle>,

    // Desired camera settings (synced with iPhone)
    selected_lens: String,
    res_preset: ResolutionPreset,
    target_fps: u32,
    target_codec: VideoCodec,
    target_bitrate_mbps: f32,
    hdr_10bit: bool,
    iphone_zoom: f32,
    focus_mode: String,
    focus_pos: f32,
    exposure_mode: String,
    iso: f32,
    shutter_denom: f32,
    exposure_bias: f32,
    wb_mode: String,
    wb_temp: f32,
    wb_tint: f32,
    torch_level: f32,
    stabilization: String,
    orientation: String,
    dim_screen: bool,

    // PC-side framing & color grading
    adjustments: ImageAdjustments,

    // Outputs
    obs_output: Option<ObsSrtOutput>,
    obs_encoder: ObsEncoder,
    obs_port: u16,
    obs_bitrate_mbps: f32,
    virtual_cam: Option<VirtualCamOutput>,
    vcam_driver_installed: bool,
    show_clean_feed: bool,

    // UI state
    right_tab: RightTab,
    show_rule_of_thirds: bool,
    dwm_applied: bool,
    ui_fps: f32,
    frame_counter: u32,
    fps_timer: Instant,
    toast_msg: Option<(String, Instant)>,
}

impl OpenCamoApp {
    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        install_win11_theme(&cc.egui_ctx);

        let ffmpeg_version = probe_ffmpeg();
        let saved_adj = load_saved_adjustments().unwrap_or_default();
        let vcam_driver_installed = is_virtual_cam_driver_installed();
        let initial_vcam = if vcam_driver_installed {
            VirtualCamOutput::start().ok()
        } else {
            None
        };

        Self {
            usb_monitor: UsbMonitor::start(),
            wifi_discovery: WifiDiscovery::start(),
            connect_tab: ConnectTab::Usb,
            manual_ip: format!("172.20.10.1:{DEFAULT_TCP_PORT}"),
            client: None,
            telemetry: Arc::new(RwLock::new(DeviceTelemetry::default())),
            link_stats: Arc::new(RwLock::new(LinkStats::default())),

            decoder: None,
            test_gen: None,
            test_mode_active: false,
            hwaccel: HwAccelMode::Cuda,
            ffmpeg_version,
            last_frame_seq: 0,
            processed_rgba: Vec::new(),
            processed_dims: (1920, 1080),
            preview_texture: None,

            selected_lens: "wide".to_string(),
            res_preset: ResolutionPreset::Fhd1080,
            target_fps: 60,
            target_codec: VideoCodec::H264,
            target_bitrate_mbps: 30.0,
            hdr_10bit: false,
            iphone_zoom: 1.0,
            focus_mode: "auto".to_string(),
            focus_pos: 0.5,
            exposure_mode: "auto".to_string(),
            iso: 100.0,
            shutter_denom: 120.0,
            exposure_bias: 0.0,
            wb_mode: "auto".to_string(),
            wb_temp: 5600.0,
            wb_tint: 0.0,
            torch_level: 0.0,
            stabilization: "standard".to_string(),
            orientation: "landscape_right".to_string(),
            dim_screen: false,

            adjustments: saved_adj,

            obs_output: None,
            obs_encoder: ObsEncoder::NvencH264,
            obs_port: 49200,
            obs_bitrate_mbps: 35.0,
            virtual_cam: initial_vcam,
            vcam_driver_installed,
            show_clean_feed: false,

            right_tab: RightTab::Camera,
            show_rule_of_thirds: false,
            dwm_applied: false,
            ui_fps: 0.0,
            frame_counter: 0,
            fps_timer: Instant::now(),
            toast_msg: None,
        }
    }

    fn set_toast(&mut self, msg: impl Into<String>) {
        self.toast_msg = Some((msg.into(), Instant::now()));
    }

    fn send_cmd(&self, cmd: CameraControlCommand) {
        if let Some(ref c) = self.client {
            c.send_command(cmd);
        }
    }

    fn connect_target(&mut self, target: ConnectionTarget) {
        self.disconnect_all();

        let (w, h) = self.res_preset.dims();
        let (video_tx, video_rx) = bounded(8);

        match VideoDecoder::start(self.target_codec, w, h, self.hwaccel, video_rx, None) {
            Ok(dec) => {
                self.decoder = Some(dec);
            }
            Err(e) => {
                self.set_toast(format!("Error FFmpeg decoder: {e}"));
                return;
            }
        }

        match StreamClient::connect(
            target,
            video_tx,
            Arc::clone(&self.telemetry),
            Arc::clone(&self.link_stats),
        ) {
            Ok(client) => {
                client.send_command(CameraControlCommand {
                    width: Some(w),
                    height: Some(h),
                    fps: Some(self.target_fps),
                    codec: Some(self.target_codec),
                    bitrate_mbps: Some(self.target_bitrate_mbps.round() as u32),
                    hdr_10bit: Some(self.hdr_10bit),
                    request_keyframe: Some(true),
                    ..Default::default()
                });
                self.client = Some(client);
                self.set_toast("Conectado al iPhone");
            }
            Err(e) => {
                self.decoder = None;
                self.link_stats.write().status_message = format!("Error: {e}");
                self.set_toast(format!("Error de conexión: {e}"));
            }
        }
    }

    fn disconnect_all(&mut self) {
        if let Some(c) = self.client.take() {
            c.disconnect();
        }
        if let Some(d) = self.decoder.take() {
            d.stop();
        }
        if let Some(t) = self.test_gen.take() {
            t.stop();
        }
        self.test_mode_active = false;
    }

    fn set_test_mode(&mut self, enable: bool) {
        if !enable {
            self.disconnect_all();
            self.set_toast("Señal de prueba detenida");
        } else {
            self.disconnect_all();
            let (w, h) = match self.res_preset {
                ResolutionPreset::Hd720 => (1280, 720),
                ResolutionPreset::Fhd1080 | ResolutionPreset::Uhd4k => (1920, 1080),
            };
            self.test_gen = Some(TestPatternGenerator::start(w, h, self.target_fps));
            self.test_mode_active = true;
            self.set_toast(format!("Señal de prueba activa ({w}×{h} @ {} fps)", self.target_fps));
        }
    }

    fn restart_decoder_for_format(&mut self) {
        let (w, h) = self.res_preset.dims();
        self.send_cmd(CameraControlCommand {
            width: Some(w),
            height: Some(h),
            fps: Some(self.target_fps),
            codec: Some(self.target_codec),
            bitrate_mbps: Some(self.target_bitrate_mbps.round() as u32),
            hdr_10bit: Some(self.hdr_10bit),
            request_keyframe: Some(true),
            ..Default::default()
        });

        if self.test_mode_active {
            self.set_test_mode(true);
        }
    }

    fn set_obs_output(&mut self, enable: bool) {
        if !enable {
            if let Some(obs) = self.obs_output.take() {
                obs.stop();
            }
            self.set_toast("Salida OBS SRT detenida");
            return;
        }

        let (w, h) = if self.processed_dims.0 > 0 && self.processed_dims.1 > 0 {
            self.processed_dims
        } else {
            self.res_preset.dims()
        };

        match ObsSrtOutput::start(
            w,
            h,
            self.target_fps,
            self.obs_port,
            self.obs_encoder,
            self.obs_bitrate_mbps.round() as u32,
        ) {
            Ok(obs) => {
                let url = obs.obs_url();
                self.obs_output = Some(obs);
                self.set_toast(format!("OBS SRT escuchando en {url}"));
            }
            Err(e) => {
                self.set_toast(format!("Error iniciando OBS SRT: {e}"));
            }
        }
    }

    fn set_virtual_cam(&mut self, enable: bool) {
        if !enable {
            self.virtual_cam = None;
            self.set_toast("Cámara Virtual detenida");
            return;
        }

        match VirtualCamOutput::start() {
            Ok(vc) => {
                self.virtual_cam = Some(vc);
                self.set_toast("Webcam 'OpenCamo Studio' activa en OBS / Discord / Zoom");
            }
            Err(e) => {
                self.set_toast(format!("Error Cámara Virtual: {e}"));
            }
        }
    }

    fn pull_and_process_frame(&mut self, ctx: &egui::Context) {
        let maybe_frame = if let Some(ref dec) = self.decoder {
            dec.latest_frame.read().clone()
        } else if let Some(ref gen) = self.test_gen {
            gen.latest_frame.read().clone()
        } else {
            None
        };

        let Some(frame) = maybe_frame else {
            return;
        };

        if frame.seq == self.last_frame_seq {
            return;
        }
        self.last_frame_seq = frame.seq;

        let (out_w, out_h) = process_rgba_frame(
            &frame.rgba,
            frame.width,
            frame.height,
            &self.adjustments,
            &mut self.processed_rgba,
        );
        self.processed_dims = (out_w, out_h);

        if let Some(ref obs) = self.obs_output {
            if obs.width == out_w && obs.height == out_h {
                obs.push_rgba(&self.processed_rgba);
            }
        }

        if let Some(ref mut vcam) = self.virtual_cam {
            vcam.push_rgba(out_w, out_h, &self.processed_rgba);
        }

        let color_img = ColorImage::from_rgba_unmultiplied(
            [out_w as usize, out_h as usize],
            &self.processed_rgba,
        );
        match self.preview_texture.as_mut() {
            Some(tex) => tex.set(color_img, TextureOptions::LINEAR),
            None => {
                self.preview_texture = Some(ctx.load_texture(
                    "opencamo-preview",
                    color_img,
                    TextureOptions::LINEAR,
                ));
            }
        }

        self.frame_counter += 1;
        let elapsed = self.fps_timer.elapsed().as_secs_f32();
        if elapsed >= 1.0 {
            self.ui_fps = self.frame_counter as f32 / elapsed;
            self.frame_counter = 0;
            self.fps_timer = Instant::now();
        }
    }
}

impl eframe::App for OpenCamoApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        if !self.dwm_applied {
            self.dwm_applied = true;
            apply_win11_native_titlebar();
        }
        self.pull_and_process_frame(ctx);

        if self.client.is_some() || self.test_mode_active {
            ctx.request_repaint();
        } else {
            ctx.request_repaint_after(std::time::Duration::from_millis(250));
        }

        // Optional Clean Feed borderless viewport for zero-overhead OBS Window Capture
        if self.show_clean_feed {
            let tex_id = self.preview_texture.as_ref().map(|t| (t.id(), t.size_vec2()));
            let mut open = self.show_clean_feed;
            ctx.show_viewport_immediate(
                egui::ViewportId::from_hash_of("opencamo-clean-feed"),
                egui::ViewportBuilder::default()
                    .with_title("OpenCamo Clean Feed (OBS)")
                    .with_inner_size([1280.0, 720.0]),
                |ctx, _class| {
                    if ctx.input(|i| i.viewport().close_requested()) {
                        open = false;
                    }
                    egui::CentralPanel::default()
                        .frame(egui::Frame::NONE.fill(Color32::BLACK))
                        .show(ctx, |ui| {
                            if let Some((id, size)) = tex_id {
                                let avail = ui.available_size();
                                let aspect = size.x / size.y.max(1.0);
                                let fit = fit_aspect(avail, aspect);
                                ui.centered_and_justified(|ui| {
                                    ui.image((id, fit));
                                });
                            } else {
                                ui.centered_and_justified(|ui| {
                                    ui.label(
                                        RichText::new("OpenCamo Clean Feed — Esperando video…")
                                            .color(TEXT_TERTIARY),
                                    );
                                });
                            }
                        });
                },
            );
            self.show_clean_feed = open;
        }

        let stats = self.link_stats.read().clone();
        if self.client.is_some() && !stats.connected {
            self.client = None;
            if let Some(d) = self.decoder.take() {
                d.stop();
            }
        }
        let tel = self.telemetry.read().clone();

        // === WINDOWS 11 FLUENT HEADER BAR ===
        egui::TopBottomPanel::top("win11_header")
            .exact_height(52.0)
            .frame(
                egui::Frame::NONE
                    .fill(BG_MICA)
                    .stroke(Stroke::new(1.0_f32, BORDER_SUBTLE))
                    .inner_margin(Margin::symmetric(16, 0)),
            )
            .show(ctx, |ui| {
                ui.horizontal_centered(|ui| {
                    // Brand mark (accent rounded dot + crisp Segoe UI Semibold title)
                    let (mark, _) = ui.allocate_exact_size(Vec2::splat(24.0), egui::Sense::hover());
                    ui.painter().rect_filled(mark, CornerRadius::same(7), ACCENT);
                    ui.painter()
                        .circle_filled(mark.center(), 4.5, ACCENT_TEXT);

                    ui.add_space(4.0);
                    ui.label(
                        RichText::new("OpenCamo Studio")
                            .font(FontId::new(15.0, semibold_family()))
                            .color(TEXT_PRIMARY),
                    );
                    ui.add_space(10.0);

                    // Status pill
                    let (dot_color, badge_text) = if stats.connected {
                        (SUCCESS, format!("En vivo · {}", stats.transport_label))
                    } else if self.test_mode_active {
                        (WARNING, "Señal de prueba".to_string())
                    } else {
                        (TEXT_TERTIARY, "Sin conexión".to_string())
                    };
                    win11_status_badge(ui, &badge_text, dot_color);

                    // Compact telemetry metrics
                    if stats.connected || self.test_mode_active {
                        ui.add_space(6.0);
                        let mut metric = format!(
                            "{}×{}  ·  {:.0} fps",
                            self.processed_dims.0, self.processed_dims.1, self.ui_fps
                        );
                        if stats.connected {
                            metric.push_str(&format!(
                                "  ·  {:.1} Mbps  ·  {:.1} ms  ·  {:.0}%{}",
                                stats.rx_mbps,
                                stats.rtt_ms,
                                tel.battery_level * 100.0,
                                if tel.battery_charging { " ⚡" } else { "" }
                            ));
                        }
                        ui.label(RichText::new(metric).size(12.0).color(TEXT_SECONDARY));
                    }

                    // Right quick-action area
                    ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                        let obs_on = self.obs_output.is_some();
                        if win11_dock_chip(
                            ui,
                            if obs_on { "● OBS SRT Activo" } else { "OBS SRT" },
                            obs_on,
                        ) {
                            self.set_obs_output(!obs_on);
                        }

                        let vc_on = self.virtual_cam.is_some();
                        if win11_dock_chip(
                            ui,
                            if vc_on { "● Cámara Virtual" } else { "Cámara Virtual" },
                            vc_on,
                        ) {
                            self.set_virtual_cam(!vc_on);
                        }

                        if win11_dock_chip(ui, "Clean Feed", self.show_clean_feed) {
                            self.show_clean_feed = !self.show_clean_feed;
                        }
                    });
                });
            });

        // === WINDOWS 11 SUBTLE FOOTER BAR ===
        egui::TopBottomPanel::bottom("win11_footer")
            .exact_height(28.0)
            .frame(
                egui::Frame::NONE
                    .fill(BG_MICA)
                    .stroke(Stroke::new(1.0_f32, BORDER_SUBTLE))
                    .inner_margin(Margin::symmetric(16, 0)),
            )
            .show(ctx, |ui| {
                ui.horizontal_centered(|ui| {
                    let (ff_dot, ff_txt) = match &self.ffmpeg_version {
                        Some(_) => (SUCCESS, "Motor GPU listo (FFmpeg NVDEC/NVENC)"),
                        None => (DANGER, "FFmpeg no detectado en PATH"),
                    };
                    let (d_rect, _) = ui.allocate_exact_size(Vec2::splat(7.0), egui::Sense::hover());
                    ui.painter().circle_filled(d_rect.center(), 3.2, ff_dot);
                    ui.label(RichText::new(ff_txt).size(11.0).color(TEXT_TERTIARY));

                    ui.label(RichText::new("  ·  ").size(11.0).color(BORDER_CONTROL));
                    ui.label(
                        RichText::new(&stats.status_message)
                            .size(11.0)
                            .color(TEXT_SECONDARY),
                    );

                    if let Some((ref msg, ts)) = self.toast_msg {
                        if ts.elapsed().as_secs() < 5 {
                            ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                                ui.label(
                                    RichText::new(msg)
                                        .font(FontId::new(11.5, semibold_family()))
                                        .color(ACCENT),
                                );
                            });
                        }
                    }
                });
            });

        // === LEFT PANEL: DEVICES & OUTPUTS (FLUENT CARDS) ===
        egui::SidePanel::left("win11_left")
            .default_width(292.0)
            .min_width(268.0)
            .max_width(340.0)
            .frame(
                egui::Frame::NONE
                    .fill(BG_SIDEBAR)
                    .inner_margin(Margin::same(12)),
            )
            .show(ctx, |ui| {
                egui::ScrollArea::vertical()
                    .auto_shrink([false; 2])
                    .show(ui, |ui| {
                        ui.spacing_mut().item_spacing.y = 10.0;

                        // CARD 1: iPhone Connection
                        win11_card(ui, |ui| {
                            ui.label(text_title("Conexión iPhone"));
                            ui.add_space(4.0);

                            win11_segmented(
                                ui,
                                &mut self.connect_tab,
                                &[(ConnectTab::Usb, "Cable USB"), (ConnectTab::Wifi, "Wi-Fi LAN")],
                            );
                            ui.add_space(6.0);

                            match self.connect_tab {
                                ConnectTab::Usb => {
                                    let usb_state = self.usb_monitor.state.read().clone();
                                    if !usb_state.service_available {
                                        ui.label(
                                            RichText::new("Driver USB de Apple no detectado")
                                                .font(FontId::new(12.0, semibold_family()))
                                                .color(WARNING),
                                        );
                                        ui.label(text_caption(
                                            "Instala 'Dispositivos Apple' (Microsoft Store) o iTunes para transmitir por cable sin lag.",
                                        ));
                                    } else if usb_state.devices.is_empty() {
                                        ui.label(text_caption(
                                            "Conecta tu iPhone por cable y abre la app OpenCamo.",
                                        ));
                                    } else {
                                        for dev in &usb_state.devices {
                                            ui.horizontal(|ui| {
                                                let short_s =
                                                    &dev.serial_number[..dev.serial_number.len().min(10)];
                                                ui.label(
                                                    RichText::new(format!("iPhone ({short_s}…)"))
                                                        .color(TEXT_PRIMARY),
                                                );
                                                ui.with_layout(
                                                    egui::Layout::right_to_left(Align::Center),
                                                    |ui| {
                                                        if win11_accent_button_sized(
                                                            ui,
                                                            "Conectar",
                                                            Vec2::new(82.0, 26.0),
                                                        )
                                                        .clicked()
                                                        {
                                                            self.connect_target(ConnectionTarget::Usb {
                                                                device_id: dev.device_id,
                                                                serial: dev.serial_number.clone(),
                                                                port: DEFAULT_TCP_PORT,
                                                            });
                                                        }
                                                    },
                                                );
                                            });
                                        }
                                    }
                                }
                                ConnectTab::Wifi => {
                                    let wifi_devs: Vec<_> = self
                                        .wifi_discovery
                                        .devices
                                        .read()
                                        .values()
                                        .cloned()
                                        .collect();
                                    if wifi_devs.is_empty() {
                                        ui.label(text_caption(
                                            "Buscando iPhones en tu red local (UDP 54322)…",
                                        ));
                                    } else {
                                        for wd in &wifi_devs {
                                            ui.horizontal(|ui| {
                                                ui.label(format!("{} · {}", wd.device_name, wd.ip));
                                                ui.with_layout(
                                                    egui::Layout::right_to_left(Align::Center),
                                                    |ui| {
                                                        if win11_accent_button_sized(
                                                            ui,
                                                            "Conectar",
                                                            Vec2::new(82.0, 26.0),
                                                        )
                                                        .clicked()
                                                        {
                                                            self.connect_target(ConnectionTarget::Wifi {
                                                                addr: format!("{}:{}", wd.ip, wd.port),
                                                            });
                                                        }
                                                    },
                                                );
                                            });
                                        }
                                    }

                                    ui.add_space(4.0);
                                    ui.label(text_caption("Dirección manual (IP:Puerto)"));
                                    ui.horizontal(|ui| {
                                        ui.add(
                                            egui::TextEdit::singleline(&mut self.manual_ip)
                                                .desired_width(152.0),
                                        );
                                        if win11_accent_button_sized(
                                            ui,
                                            "Conectar",
                                            Vec2::new(82.0, 26.0),
                                        )
                                        .clicked()
                                        {
                                            let addr = self.manual_ip.trim().to_string();
                                            self.connect_target(ConnectionTarget::Wifi { addr });
                                        }
                                    });
                                }
                            }

                            if self.client.is_some() {
                                ui.add_space(6.0);
                                if ui.button("Desconectar iPhone").clicked() {
                                    self.disconnect_all();
                                }
                            }

                            ui.add_space(4.0);
                            ui.separator();
                            let mut test_on = self.test_mode_active;
                            if win11_toggle_row(
                                ui,
                                "Señal de prueba 60 fps",
                                Some("Prueba color y OBS sin iPhone"),
                                &mut test_on,
                            ) {
                                self.set_test_mode(test_on);
                            }
                        });

                        // CARD 2: Native Windows Webcam ("OpenCamo Studio" — just like Camo!)
                        win11_card(ui, |ui| {
                            let mut vcam_on = self.virtual_cam.is_some();
                            let vcam_sub = if !self.vcam_driver_installed {
                                "Instala el driver una vez para aparecer como webcam".to_string()
                            } else {
                                match &self.virtual_cam {
                                    Some(vc) => format!("Visible como 'OpenCamo Studio' · {} frames", vc.frames_sent),
                                    None => "Aparece en OBS, Discord, Zoom, Chrome".to_string(),
                                }
                            };
                            if win11_toggle_row(
                                ui,
                                "Webcam Windows (OpenCamo Studio)",
                                Some(&vcam_sub),
                                &mut vcam_on,
                            ) {
                                self.set_virtual_cam(vcam_on);
                            }

                            if !self.vcam_driver_installed {
                                ui.add_space(4.0);
                                if win11_accent_button_sized(
                                    ui,
                                    "Instalar webcam 'OpenCamo Studio' (1 clic)",
                                    Vec2::new(ui.available_width(), 30.0),
                                )
                                .clicked()
                                {
                                    match install_opencamo_webcam_driver() {
                                        Ok(_) => {
                                            self.vcam_driver_installed =
                                                is_virtual_cam_driver_installed();
                                            self.set_virtual_cam(true);
                                            self.set_toast(
                                                "¡Listo! Ya sales como cámara 'OpenCamo Studio' en OBS y Discord",
                                            );
                                        }
                                        Err(e) => {
                                            self.set_toast(format!("Error instalando webcam: {e}"));
                                        }
                                    }
                                }
                            } else {
                                ui.horizontal(|ui| {
                                    ui.label(
                                        RichText::new("✓ Registrada como 'OpenCamo Studio'")
                                            .size(11.0)
                                            .color(SUCCESS),
                                    );
                                    ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                                        if ui.small_button("Desinstalar").clicked() {
                                            self.virtual_cam = None;
                                            if uninstall_opencamo_webcam_driver().is_ok() {
                                                self.vcam_driver_installed = false;
                                                self.set_toast("Webcam desinstalada de Windows");
                                            }
                                        }
                                    });
                                });
                            }
                        });

                        // CARD 3: Direct OBS Studio SRT Output & GPU Decoder
                        win11_card(ui, |ui| {
                            let mut obs_on = self.obs_output.is_some();
                            if win11_toggle_row(
                                ui,
                                "Salida Extra OBS (SRT)",
                                Some("Opcional si no usas la Webcam"),
                                &mut obs_on,
                            ) {
                                self.set_obs_output(obs_on);
                            }

                            if obs_on {
                                ui.add_space(4.0);
                                ui.label(text_caption("Codificador de salida"));
                                egui::ComboBox::from_id_salt("win11_obs_enc")
                                    .selected_text(self.obs_encoder.label())
                                    .width(ui.available_width())
                                    .show_ui(ui, |ui| {
                                        for enc in [
                                            ObsEncoder::NvencH264,
                                            ObsEncoder::NvencHevc,
                                            ObsEncoder::X264Cpu,
                                        ] {
                                            ui.selectable_value(&mut self.obs_encoder, enc, enc.label());
                                        }
                                    });

                                let br_label = format!("{:.0} Mbps", self.obs_bitrate_mbps);
                                win11_slider(
                                    ui,
                                    "Bitrate hacia OBS",
                                    &br_label,
                                    &mut self.obs_bitrate_mbps,
                                    8.0..=80.0,
                                    false,
                                );

                                let obs_url = format!(
                                    "srt://127.0.0.1:{}?mode=caller&latency=20",
                                    self.obs_port
                                );
                                if win11_accent_button_sized(
                                    ui,
                                    "Copiar URL SRT para OBS",
                                    Vec2::new(ui.available_width(), 28.0),
                                )
                                .clicked()
                                {
                                    ctx.copy_text(obs_url);
                                    self.set_toast("URL SRT copiada");
                                }
                            }

                            ui.separator();
                            ui.label(text_caption("Aceleración de decodificado GPU"));
                            egui::ComboBox::from_id_salt("win11_hwaccel")
                                .selected_text(self.hwaccel.label())
                                .width(ui.available_width())
                                .show_ui(ui, |ui| {
                                    for mode in [
                                        HwAccelMode::Cuda,
                                        HwAccelMode::D3d11va,
                                        HwAccelMode::Auto,
                                        HwAccelMode::Cpu,
                                    ] {
                                        ui.selectable_value(&mut self.hwaccel, mode, mode.label());
                                    }
                                });
                        });
                    });
            });

        // === RIGHT PANEL: INSPECTOR (FLUENT CARDS) ===
        egui::SidePanel::right("win11_right")
            .default_width(326.0)
            .min_width(292.0)
            .max_width(380.0)
            .frame(
                egui::Frame::NONE
                    .fill(BG_SIDEBAR)
                    .inner_margin(Margin::same(12)),
            )
            .show(ctx, |ui| {
                win11_segmented(
                    ui,
                    &mut self.right_tab,
                    &[
                        (RightTab::Camera, "Cámara"),
                        (RightTab::ManualPro, "Manual Pro"),
                        (RightTab::ColorFraming, "Color"),
                    ],
                );
                ui.add_space(10.0);

                egui::ScrollArea::vertical()
                    .auto_shrink([false; 2])
                    .show(ui, |ui| {
                        ui.spacing_mut().item_spacing.y = 10.0;
                        match self.right_tab {
                            RightTab::Camera => self.render_camera_tab(ui, &tel),
                            RightTab::ManualPro => self.render_manual_pro_tab(ui),
                            RightTab::ColorFraming => self.render_color_tab(ui),
                        }
                    });
            });

        // === CENTER VIDEO STAGE (RECESSED OBSIDIAN CANVAS + ACRYLIC FLOATING DOCK) ===
        egui::CentralPanel::default()
            .frame(
                egui::Frame::NONE
                    .fill(BG_STAGE)
                    .inner_margin(Margin::same(14)),
            )
            .show(ctx, |ui| {
                let stage_rect = ui.available_rect_before_wrap();
                let dock_height = 44.0;
                let video_area = Rect::from_min_max(
                    stage_rect.min,
                    egui::pos2(stage_rect.max.x, (stage_rect.max.y - dock_height - 10.0).max(stage_rect.min.y + 120.0)),
                );

                // Subtle rounded stage backing
                ui.painter().rect(
                    video_area,
                    CornerRadius::same(10),
                    Color32::from_rgb(12, 12, 12),
                    Stroke::new(1.0_f32, BORDER_SUBTLE),
                    StrokeKind::Inside,
                );

                if let Some(ref tex) = self.preview_texture {
                    let size = tex.size_vec2();
                    let aspect = size.x / size.y.max(1.0);
                    let fit = fit_aspect(video_area.size() - Vec2::splat(16.0), aspect);
                    let img_rect = Rect::from_center_size(video_area.center(), fit);

                    ui.painter().image(
                        tex.id(),
                        img_rect,
                        Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
                        Color32::WHITE,
                    );
                    ui.painter().rect_stroke(
                        img_rect,
                        CornerRadius::same(6),
                        Stroke::new(1.0_f32, BORDER_CONTROL),
                        StrokeKind::Outside,
                    );

                    if self.show_rule_of_thirds {
                        draw_rule_of_thirds(ui.painter(), img_rect);
                    }
                } else {
                    // Clean Windows 11 empty state card in center
                    let center = video_area.center();
                    ui.painter().circle_stroke(
                        center - Vec2::new(0.0, 36.0),
                        24.0,
                        Stroke::new(2.0_f32, BORDER_CONTROL),
                    );
                    ui.painter()
                        .circle_filled(center - Vec2::new(0.0, 36.0), 8.0, ACCENT);
                    ui.painter().text(
                        center + Vec2::new(0.0, 8.0),
                        egui::Align2::CENTER_CENTER,
                        "Listo para recibir tu iPhone",
                        FontId::new(16.0, semibold_family()),
                        TEXT_PRIMARY,
                    );
                    ui.painter().text(
                        center + Vec2::new(0.0, 32.0),
                        egui::Align2::CENTER_CENTER,
                        "Conecta por cable USB, Wi-Fi o activa 'Señal de prueba 60 fps' a la izquierda",
                        FontId::proportional(12.5),
                        TEXT_TERTIARY,
                    );
                }

                // Floating Acrylic bottom toolbar centered beneath preview
                let dock_area = Rect::from_min_max(
                    egui::pos2(stage_rect.min.x, video_area.max.y + 10.0),
                    stage_rect.max,
                );
                ui.scope_builder(egui::UiBuilder::new().max_rect(dock_area), |ui| {
                    ui.centered_and_justified(|ui| {
                        egui::Frame::NONE
                            .fill(Color32::from_rgba_unmultiplied(40, 40, 40, 235))
                            .stroke(Stroke::new(1.0_f32, BORDER_CONTROL))
                            .corner_radius(CornerRadius::same(18))
                            .inner_margin(Margin::symmetric(10, 6))
                            .show(ui, |ui| {
                                ui.horizontal(|ui| {
                                    ui.spacing_mut().item_spacing.x = 6.0;
                                    if win11_dock_chip(ui, "Cuadrícula 3×3", self.show_rule_of_thirds) {
                                        self.show_rule_of_thirds = !self.show_rule_of_thirds;
                                    }
                                    if win11_dock_chip(ui, "Espejo H", self.adjustments.flip_h) {
                                        self.adjustments.flip_h = !self.adjustments.flip_h;
                                    }
                                    if win11_dock_chip(
                                        ui,
                                        &format!("Rotar {}", self.adjustments.rotation.label()),
                                        self.adjustments.rotation != Rotation::Deg0,
                                    ) {
                                        self.adjustments.rotation = match self.adjustments.rotation {
                                            Rotation::Deg0 => Rotation::Deg90,
                                            Rotation::Deg90 => Rotation::Deg180,
                                            Rotation::Deg180 => Rotation::Deg270,
                                            Rotation::Deg270 => Rotation::Deg0,
                                        };
                                    }
                                    if self.client.is_some()
                                        && win11_dock_chip(ui, "Forzar Keyframe", false)
                                    {
                                        self.send_cmd(CameraControlCommand {
                                            request_keyframe: Some(true),
                                            ..Default::default()
                                        });
                                        self.set_toast("Keyframe IDR solicitado al iPhone");
                                    }
                                });
                            });
                    });
                });
            });
    }
}

impl OpenCamoApp {
    fn render_camera_tab(&mut self, ui: &mut egui::Ui, tel: &DeviceTelemetry) {
        // Card: Lens Selection
        win11_card(ui, |ui| {
            ui.label(text_card_header("Lente del iPhone"));
            ui.add_space(4.0);
            for lens in &tel.lenses {
                let selected = self.selected_lens == lens.id;
                let btn = egui::Button::new(
                    RichText::new(&lens.name)
                        .font(FontId::new(
                            12.5,
                            if selected {
                                semibold_family()
                            } else {
                                egui::FontFamily::Proportional
                            },
                        ))
                        .color(if selected { ACCENT_TEXT } else { TEXT_PRIMARY }),
                )
                .fill(if selected { ACCENT } else { BG_CONTROL })
                .stroke(if selected {
                    Stroke::NONE
                } else {
                    Stroke::new(1.0_f32, BORDER_SUBTLE)
                })
                .corner_radius(CornerRadius::same(6))
                .min_size(Vec2::new(ui.available_width(), 30.0));

                if ui.add(btn).clicked() {
                    self.selected_lens = lens.id.clone();
                    self.send_cmd(CameraControlCommand {
                        lens_id: Some(lens.id.clone()),
                        ..Default::default()
                    });
                }
            }
        });

        // Card: Video Quality
        win11_card(ui, |ui| {
            ui.label(text_card_header("Formato y Calidad"));
            ui.add_space(4.0);

            let mut format_changed = false;
            ui.label(text_caption("Resolución"));
            format_changed |= win11_segmented(
                ui,
                &mut self.res_preset,
                &[
                    (ResolutionPreset::Hd720, ResolutionPreset::Hd720.short_label()),
                    (ResolutionPreset::Fhd1080, ResolutionPreset::Fhd1080.short_label()),
                    (ResolutionPreset::Uhd4k, ResolutionPreset::Uhd4k.short_label()),
                ],
            );

            ui.label(text_caption("Cuadros por segundo (FPS)"));
            format_changed |= win11_segmented(
                ui,
                &mut self.target_fps,
                &[(24, "24 fps"), (30, "30 fps"), (60, "60 fps")],
            );

            ui.label(text_caption("Códec de hardware (VideoToolbox)"));
            format_changed |= win11_segmented(
                ui,
                &mut self.target_codec,
                &[(VideoCodec::Hevc, "HEVC (H.265)"), (VideoCodec::H264, "H.264")],
            );

            let br_txt = format!("{:.0} Mbps", self.target_bitrate_mbps);
            if win11_slider(
                ui,
                "Bitrate desde iPhone",
                &br_txt,
                &mut self.target_bitrate_mbps,
                6.0..=80.0,
                false,
            ) {
                self.send_cmd(CameraControlCommand {
                    bitrate_mbps: Some(self.target_bitrate_mbps.round() as u32),
                    ..Default::default()
                });
            }

            ui.separator();
            if win11_toggle_row(
                ui,
                "HDR 10-bit (HEVC Main10)",
                Some("Mayor rango dinámico en iPhone compatibles"),
                &mut self.hdr_10bit,
            ) {
                format_changed = true;
            }

            if format_changed {
                self.restart_decoder_for_format();
            }
        });

        // Card: Optics & Power
        win11_card(ui, |ui| {
            ui.label(text_card_header("Óptica y Utilidades"));
            ui.add_space(4.0);

            let zoom_txt = format!("{:.2}x", self.iphone_zoom);
            if win11_slider(
                ui,
                "Zoom óptico / sensor",
                &zoom_txt,
                &mut self.iphone_zoom,
                1.0..=8.0,
                false,
            ) {
                self.send_cmd(CameraControlCommand {
                    zoom: Some(self.iphone_zoom),
                    ..Default::default()
                });
            }

            let torch_txt = format!("{:.0}%", self.torch_level * 100.0);
            if win11_slider(
                ui,
                "Linterna / Flash LED",
                &torch_txt,
                &mut self.torch_level,
                0.0..=1.0,
                false,
            ) {
                self.send_cmd(CameraControlCommand {
                    torch_level: Some(self.torch_level),
                    ..Default::default()
                });
            }

            ui.label(text_caption("Estabilización"));
            egui::ComboBox::from_id_salt("win11_stab")
                .selected_text(&self.stabilization)
                .width(ui.available_width())
                .show_ui(ui, |ui| {
                    for s in ["off", "standard", "cinematic", "cinematic_extended"] {
                        if ui
                            .selectable_value(&mut self.stabilization, s.to_string(), s)
                            .changed()
                        {
                            self.send_cmd(CameraControlCommand {
                                stabilization: Some(self.stabilization.clone()),
                                ..Default::default()
                            });
                        }
                    }
                });

            ui.label(text_caption("Orientación del sensor"));
            egui::ComboBox::from_id_salt("win11_orient")
                .selected_text(&self.orientation)
                .width(ui.available_width())
                .show_ui(ui, |ui| {
                    for o in ["landscape_right", "landscape_left", "portrait"] {
                        if ui
                            .selectable_value(&mut self.orientation, o.to_string(), o)
                            .changed()
                        {
                            self.send_cmd(CameraControlCommand {
                                orientation: Some(self.orientation.clone()),
                                ..Default::default()
                            });
                        }
                    }
                });

            ui.separator();
            if win11_toggle_row(
                ui,
                "Modo Ahorro OLED",
                Some("Oscurece la pantalla del iPhone en streams largos"),
                &mut self.dim_screen,
            ) {
                self.send_cmd(CameraControlCommand {
                    dim_screen: Some(self.dim_screen),
                    ..Default::default()
                });
            }
        });
    }

    fn render_manual_pro_tab(&mut self, ui: &mut egui::Ui) {
        // Card: Focus
        win11_card(ui, |ui| {
            ui.label(text_card_header("Enfoque (Focus)"));
            ui.add_space(4.0);

            let mut fmode = mode_to_idx(&self.focus_mode);
            if win11_segmented(ui, &mut fmode, &[(0, "Auto"), (1, "Bloqueado"), (2, "Manual")]) {
                self.focus_mode = idx_to_mode(fmode).to_string();
                self.send_cmd(CameraControlCommand {
                    focus_mode: Some(self.focus_mode.clone()),
                    focus_position: if self.focus_mode == "manual" {
                        Some(self.focus_pos)
                    } else {
                        None
                    },
                    ..Default::default()
                });
            }

            if self.focus_mode == "manual" {
                let txt = format!("{:.2}", self.focus_pos);
                if win11_slider(
                    ui,
                    "Distancia (0 = Macro · 1 = Infinito)",
                    &txt,
                    &mut self.focus_pos,
                    0.0..=1.0,
                    false,
                ) {
                    self.send_cmd(CameraControlCommand {
                        focus_mode: Some("manual".to_string()),
                        focus_position: Some(self.focus_pos),
                        ..Default::default()
                    });
                }
            }
        });

        // Card: Exposure
        win11_card(ui, |ui| {
            ui.label(text_card_header("Exposición (ISO y Obturación)"));
            ui.add_space(4.0);

            let mut emode = mode_to_idx(&self.exposure_mode);
            if win11_segmented(ui, &mut emode, &[(0, "Auto"), (1, "Bloqueada"), (2, "Manual")]) {
                self.exposure_mode = idx_to_mode(emode).to_string();
                self.send_cmd(CameraControlCommand {
                    exposure_mode: Some(self.exposure_mode.clone()),
                    iso: if self.exposure_mode == "manual" {
                        Some(self.iso)
                    } else {
                        None
                    },
                    shutter_denominator: if self.exposure_mode == "manual" {
                        Some(self.shutter_denom)
                    } else {
                        None
                    },
                    ..Default::default()
                });
            }

            if self.exposure_mode == "manual" {
                let iso_txt = format!("ISO {:.0}", self.iso);
                if win11_slider(ui, "Sensibilidad ISO", &iso_txt, &mut self.iso, 32.0..=3200.0, true) {
                    self.send_cmd(CameraControlCommand {
                        exposure_mode: Some("manual".to_string()),
                        iso: Some(self.iso),
                        shutter_denominator: Some(self.shutter_denom),
                        ..Default::default()
                    });
                }

                let shut_txt = format!("1/{:.0} s", self.shutter_denom);
                if win11_slider(
                    ui,
                    "Velocidad de obturación",
                    &shut_txt,
                    &mut self.shutter_denom,
                    24.0..=2000.0,
                    true,
                ) {
                    self.send_cmd(CameraControlCommand {
                        exposure_mode: Some("manual".to_string()),
                        iso: Some(self.iso),
                        shutter_denominator: Some(self.shutter_denom),
                        ..Default::default()
                    });
                }

                ui.horizontal_wrapped(|ui| {
                    for denom in [48.0, 60.0, 120.0, 240.0] {
                        if ui.button(format!("1/{denom:.0}s")).clicked() {
                            self.shutter_denom = denom;
                            self.send_cmd(CameraControlCommand {
                                exposure_mode: Some("manual".to_string()),
                                iso: Some(self.iso),
                                shutter_denominator: Some(self.shutter_denom),
                                ..Default::default()
                            });
                        }
                    }
                });
            } else {
                let ev_txt = format!("{:+.2} EV", self.exposure_bias);
                if win11_slider(
                    ui,
                    "Compensación EV",
                    &ev_txt,
                    &mut self.exposure_bias,
                    -2.0..=2.0,
                    false,
                ) {
                    self.send_cmd(CameraControlCommand {
                        exposure_bias: Some(self.exposure_bias),
                        ..Default::default()
                    });
                }
            }
        });

        // Card: White Balance
        win11_card(ui, |ui| {
            ui.label(text_card_header("Balance de Blancos"));
            ui.add_space(4.0);

            let mut wmode = mode_to_idx(&self.wb_mode);
            if win11_segmented(ui, &mut wmode, &[(0, "Auto"), (1, "Bloqueado"), (2, "Manual")]) {
                self.wb_mode = idx_to_mode(wmode).to_string();
                self.send_cmd(CameraControlCommand {
                    wb_mode: Some(self.wb_mode.clone()),
                    wb_temperature: if self.wb_mode == "manual" {
                        Some(self.wb_temp)
                    } else {
                        None
                    },
                    wb_tint: if self.wb_mode == "manual" {
                        Some(self.wb_tint)
                    } else {
                        None
                    },
                    ..Default::default()
                });
            }

            if self.wb_mode == "manual" {
                let mut wb_changed = false;
                let k_txt = format!("{:.0} K", self.wb_temp);
                wb_changed |= win11_slider(
                    ui,
                    "Temperatura",
                    &k_txt,
                    &mut self.wb_temp,
                    2500.0..=8000.0,
                    false,
                );
                let t_txt = format!("{:+.0}", self.wb_tint);
                wb_changed |= win11_slider(
                    ui,
                    "Tinte (Verde ↔ Magenta)",
                    &t_txt,
                    &mut self.wb_tint,
                    -150.0..=150.0,
                    false,
                );
                if wb_changed {
                    self.send_cmd(CameraControlCommand {
                        wb_mode: Some("manual".to_string()),
                        wb_temperature: Some(self.wb_temp),
                        wb_tint: Some(self.wb_tint),
                        ..Default::default()
                    });
                }
            }
        });
    }

    fn render_color_tab(&mut self, ui: &mut egui::Ui) {
        // Card: Presets
        win11_card(ui, |ui| {
            ui.label(text_card_header("Perfiles de Color (Presets)"));
            ui.add_space(4.0);
            ui.horizontal_wrapped(|ui| {
                if ui.button("Neutral").clicked() {
                    self.adjustments = ImageAdjustments::preset_neutral();
                }
                if ui.button("Cinema Warm").clicked() {
                    self.adjustments = ImageAdjustments::preset_cinema_warm();
                }
                if ui.button("Clean Stream").clicked() {
                    self.adjustments = ImageAdjustments::preset_clean_stream();
                }
                if ui.button("Moody").clicked() {
                    self.adjustments = ImageAdjustments::preset_moody_contrast();
                }
                if ui.button("Cool Tech").clicked() {
                    self.adjustments = ImageAdjustments::preset_cool_tech();
                }
            });
        });

        // Card: Framing
        win11_card(ui, |ui| {
            ui.label(text_card_header("Encuadre y Recorte"));
            ui.add_space(4.0);

            let z_txt = format!("{:.2}x", self.adjustments.zoom);
            win11_slider(ui, "Zoom digital", &z_txt, &mut self.adjustments.zoom, 1.0..=4.0, false);

            let px_txt = format!("{:+.2}", self.adjustments.pan_x);
            win11_slider(ui, "Desplazamiento X", &px_txt, &mut self.adjustments.pan_x, -1.0..=1.0, false);

            let py_txt = format!("{:+.2}", self.adjustments.pan_y);
            win11_slider(ui, "Desplazamiento Y", &py_txt, &mut self.adjustments.pan_y, -1.0..=1.0, false);

            ui.label(text_caption("Rotación"));
            win11_segmented(
                ui,
                &mut self.adjustments.rotation,
                &[
                    (Rotation::Deg0, "0°"),
                    (Rotation::Deg90, "90°"),
                    (Rotation::Deg180, "180°"),
                    (Rotation::Deg270, "270°"),
                ],
            );

            ui.separator();
            win11_toggle_row(ui, "Espejo horizontal", None, &mut self.adjustments.flip_h);
            win11_toggle_row(ui, "Voltear vertical", None, &mut self.adjustments.flip_v);
        });

        // Card: Color Grading
        win11_card(ui, |ui| {
            ui.label(text_card_header("Color Grading en Tiempo Real"));
            ui.add_space(4.0);

            let exp_t = format!("{:+.2}", self.adjustments.exposure);
            win11_slider(ui, "Exposición", &exp_t, &mut self.adjustments.exposure, -1.0..=1.0, false);

            let con_t = format!("{:.2}", self.adjustments.contrast);
            win11_slider(ui, "Contraste", &con_t, &mut self.adjustments.contrast, 0.5..=2.0, false);

            let sat_t = format!("{:.2}", self.adjustments.saturation);
            win11_slider(ui, "Saturación", &sat_t, &mut self.adjustments.saturation, 0.0..=2.0, false);

            let tmp_t = format!("{:+.2}", self.adjustments.temperature);
            win11_slider(ui, "Temperatura", &tmp_t, &mut self.adjustments.temperature, -1.0..=1.0, false);

            let tnt_t = format!("{:+.2}", self.adjustments.tint);
            win11_slider(ui, "Tinte", &tnt_t, &mut self.adjustments.tint, -1.0..=1.0, false);

            let gam_t = format!("{:.2}", self.adjustments.gamma);
            win11_slider(ui, "Gamma", &gam_t, &mut self.adjustments.gamma, 0.5..=2.0, false);

            let vig_t = format!("{:.0}%", self.adjustments.vignette * 100.0);
            win11_slider(ui, "Viñeta", &vig_t, &mut self.adjustments.vignette, 0.0..=1.0, false);

            ui.add_space(6.0);
            ui.horizontal(|ui| {
                if win11_accent_button(ui, "Guardar preset").clicked() {
                    match save_adjustments(&self.adjustments) {
                        Ok(_) => self.set_toast("Preset guardado"),
                        Err(e) => self.set_toast(format!("Error guardando: {e}")),
                    }
                }
                if ui.button("Restablecer").clicked() {
                    self.adjustments = ImageAdjustments::default();
                }
            });
        });
    }
}

fn mode_to_idx(m: &str) -> u8 {
    match m {
        "locked" => 1,
        "manual" => 2,
        _ => 0,
    }
}

fn idx_to_mode(i: u8) -> &'static str {
    match i {
        1 => "locked",
        2 => "manual",
        _ => "auto",
    }
}

fn fit_aspect(avail: Vec2, aspect: f32) -> Vec2 {
    let avail_w = avail.x.max(1.0);
    let avail_h = avail.y.max(1.0);
    if avail_w / avail_h > aspect {
        Vec2::new(avail_h * aspect, avail_h)
    } else {
        Vec2::new(avail_w, avail_w / aspect)
    }
}

fn draw_rule_of_thirds(painter: &egui::Painter, rect: Rect) {
    let stroke = Stroke::new(1.0_f32, Color32::from_rgba_unmultiplied(255, 255, 255, 85));
    for i in 1..=2 {
        let f = i as f32 / 3.0;
        let x = rect.left() + rect.width() * f;
        let y = rect.top() + rect.height() * f;
        painter.line_segment([egui::pos2(x, rect.top()), egui::pos2(x, rect.bottom())], stroke);
        painter.line_segment([egui::pos2(rect.left(), y), egui::pos2(rect.right(), y)], stroke);
    }
}

fn preset_file_path() -> Option<std::path::PathBuf> {
    let dirs = directories::ProjectDirs::from("io", "opencamo", "OpenCamoStudio")?;
    Some(dirs.config_dir().join("preset.json"))
}

fn save_adjustments(adj: &ImageAdjustments) -> anyhow::Result<()> {
    let path = preset_file_path().ok_or_else(|| anyhow::anyhow!("No config directory"))?;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let json = serde_json::to_string_pretty(adj)?;
    std::fs::write(path, json)?;
    Ok(())
}

fn load_saved_adjustments() -> Option<ImageAdjustments> {
    let path = preset_file_path()?;
    let content = std::fs::read_to_string(path).ok()?;
    serde_json::from_str(&content).ok()
}
