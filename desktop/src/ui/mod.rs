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
use serde::{Deserialize, Serialize};
use std::sync::Arc;
use std::time::Instant;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RightTab {
    Camera,
    ManualPro,
    ColorOutput,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
enum ConnectMode {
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

#[derive(Debug, Clone, Serialize, Deserialize)]
struct PersistedConfig {
    last_ip: String,
    connect_mode: ConnectMode,
    #[serde(default = "default_true")]
    auto_connect_lan: bool,
    adjustments: ImageAdjustments,
}

fn default_true() -> bool {
    true
}

impl Default for PersistedConfig {
    fn default() -> Self {
        Self {
            last_ip: "192.168.1.177".to_string(),
            connect_mode: ConnectMode::Wifi,
            auto_connect_lan: true,
            adjustments: ImageAdjustments::default(),
        }
    }
}

pub struct OpenCamoApp {
    usb_monitor: UsbMonitor,
    wifi_discovery: WifiDiscovery,
    connect_mode: ConnectMode,
    auto_connect_lan: bool,
    last_auto_attempt: Instant,
    manual_ip: String,
    client: Option<StreamClient>,
    telemetry: Arc<RwLock<DeviceTelemetry>>,
    link_stats: Arc<RwLock<LinkStats>>,

    decoder: Option<VideoDecoder>,
    test_gen: Option<TestPatternGenerator>,
    test_mode_active: bool,
    hwaccel: HwAccelMode,
    ffmpeg_version: Option<String>,
    last_frame_seq: u64,
    processed_rgba: Vec<u8>,
    processed_dims: (u32, u32),
    preview_texture: Option<TextureHandle>,

    // Remote iPhone camera state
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

    // PC image adjustments & color preset
    adjustments: ImageAdjustments,
    active_preset_name: String,

    // Outputs
    obs_output: Option<ObsSrtOutput>,
    obs_encoder: ObsEncoder,
    obs_port: u16,
    obs_bitrate_mbps: f32,
    virtual_cam: Option<VirtualCamOutput>,
    vcam_driver_installed: bool,
    show_clean_feed: bool,

    // UI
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
        install_minimal_theme(&cc.egui_ctx);

        let ffmpeg_version = probe_ffmpeg();
        let cfg = load_config().unwrap_or_default();
        let vcam_driver_installed = is_virtual_cam_driver_installed();
        let initial_vcam = if vcam_driver_installed {
            VirtualCamOutput::start().ok()
        } else {
            None
        };

        Self {
            usb_monitor: UsbMonitor::start(),
            wifi_discovery: WifiDiscovery::start(Some(cfg.last_ip.clone())),
            connect_mode: cfg.connect_mode,
            auto_connect_lan: cfg.auto_connect_lan,
            last_auto_attempt: Instant::now() - std::time::Duration::from_secs(10),
            manual_ip: cfg.last_ip,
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
            // 16 Mbps is the sweet spot for zero-lag Router LAN (PC Ethernet <-> Router <-> iPhone 5GHz Wi-Fi)
            target_bitrate_mbps: 16.0,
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

            adjustments: cfg.adjustments,
            active_preset_name: "Natural (Defecto)".to_string(),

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

    fn persist_now(&self) {
        self.wifi_discovery.set_hint_ip(self.manual_ip.trim().to_string());
        let _ = save_config(&PersistedConfig {
            last_ip: self.manual_ip.trim().to_string(),
            connect_mode: self.connect_mode,
            auto_connect_lan: self.auto_connect_lan,
            adjustments: self.adjustments.clone(),
        });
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
        self.persist_now();

        let (w, h) = self.res_preset.dims();
        // Ultra-tight 2-frame queue prevents RAM buffering lag over Router LAN!
        let (video_tx, video_rx) = bounded(2);

        match VideoDecoder::start(self.target_codec, w, h, self.hwaccel, video_rx, None) {
            Ok(dec) => self.decoder = Some(dec),
            Err(e) => {
                self.set_toast(format!("Error FFmpeg: {e}"));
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
                self.set_toast("iPhone conectado en vivo");
            }
            Err(e) => {
                self.decoder = None;
                self.link_stats.write().status_message = format!("{e}");
                self.set_toast(format!("{e}"));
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
            self.set_toast(format!("Señal de prueba activa ({w}×{h} @ {} FPS)", self.target_fps));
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

        // Restart local FFmpeg scaler if resolution changed while connected
        if self.client.is_some() {
            // Reconnect decoder dimensions cleanly via keyframe request
            if let Some(ref c) = self.client {
                c.send_command(CameraControlCommand {
                    request_keyframe: Some(true),
                    ..Default::default()
                });
            }
        } else if self.test_mode_active {
            self.set_test_mode(true);
        }
    }

    fn set_obs_output(&mut self, enable: bool) {
        if !enable {
            if let Some(obs) = self.obs_output.take() {
                obs.stop();
            }
            self.set_toast("Salida SRT detenida");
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
                self.set_toast(format!("SRT activo: {url}"));
            }
            Err(e) => self.set_toast(format!("Error OBS SRT: {e}")),
        }
    }

    fn set_virtual_cam(&mut self, enable: bool) {
        if !enable {
            self.virtual_cam = None;
            self.set_toast("Webcam detenida");
            return;
        }
        match VirtualCamOutput::start() {
            Ok(vc) => {
                self.virtual_cam = Some(vc);
                self.set_toast("Webcam 'OpenCamo Studio' activa");
            }
            Err(e) => self.set_toast(format!("Error Webcam: {e}")),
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

        // Optional Clean Feed pop-out window
        if self.show_clean_feed {
            let tex_id = self.preview_texture.as_ref().map(|t| (t.id(), t.size_vec2()));
            let mut open = self.show_clean_feed;
            ctx.show_viewport_immediate(
                egui::ViewportId::from_hash_of("opencamo-clean-feed"),
                egui::ViewportBuilder::default()
                    .with_title("OpenCamo Clean Feed (OBS)")
                    .with_inner_size([1280.0, 720.0]),
                |ctx, _| {
                    if ctx.input(|i| i.viewport().close_requested()) {
                        open = false;
                    }
                    egui::CentralPanel::default()
                        .frame(egui::Frame::NONE.fill(Color32::BLACK))
                        .show(ctx, |ui| {
                            if let Some((id, size)) = tex_id {
                                let avail = ui.available_size();
                                let fit = fit_aspect(avail, size.x / size.y.max(1.0));
                                ui.centered_and_justified(|ui| {
                                    ui.image((id, fit));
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

        // Camo-style Zero-Touch Router LAN Auto-Connect (PC Ethernet <-> Router <-> iPhone Wi-Fi)
        if self.auto_connect_lan
            && self.client.is_none()
            && !self.test_mode_active
            && self.last_auto_attempt.elapsed() >= std::time::Duration::from_secs(3)
        {
            let found_lan = self
                .wifi_discovery
                .devices
                .read()
                .values()
                .next()
                .cloned();
            let found_usb = self.usb_monitor.state.read().devices.first().cloned();

            if let Some(d) = found_lan {
                self.last_auto_attempt = Instant::now();
                self.connect_mode = ConnectMode::Wifi;
                self.manual_ip = d.ip.to_string();
                self.connect_target(ConnectionTarget::Wifi {
                    addr: format!("{}:{}", d.ip, d.port),
                });
            } else if let Some(u) = found_usb {
                self.last_auto_attempt = Instant::now();
                self.connect_mode = ConnectMode::Usb;
                self.connect_target(ConnectionTarget::Usb {
                    device_id: u.device_id,
                    serial: u.serial_number,
                    port: DEFAULT_TCP_PORT,
                });
            }
        }
        let tel = self.telemetry.read().clone();

        // =====================================================================
        // 1. TOP HEADER BAR (Matches `Shorts Studio 4K` header 1:1)
        // =====================================================================
        egui::TopBottomPanel::top("minimal_top_header")
            .exact_height(46.0)
            .frame(
                egui::Frame::NONE
                    .fill(WIN_BG)
                    .stroke(Stroke::new(1.0_f32, WIN_DIVIDER))
                    .inner_margin(Margin::symmetric(16, 0)),
            )
            .show(ctx, |ui| {
                ui.horizontal_centered(|ui| {
                    ui.label(
                        RichText::new("OpenCamo Studio")
                            .font(FontId::new(15.5, semibold()))
                            .color(WIN_TEXT),
                    );
                    ui.add_space(4.0);
                    ui.label(
                        RichText::new("4K 60 FPS · Webcam Directa")
                            .size(11.5)
                            .color(WIN_TEXT_MUTED),
                    );
                    ui.add_space(12.0);

                    if header_pill_toggle(ui, &mut self.connect_mode, ConnectMode::Wifi, "Red Local (Router)") {
                        self.persist_now();
                    }
                    if header_pill_toggle(ui, &mut self.connect_mode, ConnectMode::Usb, "Cable USB") {
                        self.persist_now();
                    }

                    ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                        let test_lbl = if self.test_mode_active {
                            "Detener prueba"
                        } else {
                            "Señal prueba"
                        };
                        if flat_button(ui, test_lbl, self.test_mode_active).clicked() {
                            self.set_test_mode(!self.test_mode_active);
                        }

                        if flat_button(ui, "Clean Feed", self.show_clean_feed).clicked() {
                            self.show_clean_feed = !self.show_clean_feed;
                        }

                        ui.add_space(8.0);
                        let vcam_ok = self.virtual_cam.is_some() && self.vcam_driver_installed;
                        status_dot_label(
                            ui,
                            if vcam_ok { "Webcam Activa" } else { "Webcam Off" },
                            if vcam_ok { WIN_OK } else { WIN_TEXT_MUTED },
                            if vcam_ok { WIN_TEXT_SEC } else { WIN_TEXT_MUTED },
                        );

                        ui.add_space(6.0);
                        let gpu_ok = self.ffmpeg_version.is_some();
                        status_dot_label(
                            ui,
                            if gpu_ok { "NVDEC GPU" } else { "Sin FFmpeg" },
                            if gpu_ok { WIN_OK } else { WIN_ERR },
                            if gpu_ok { WIN_OK } else { WIN_ERR },
                        );
                    });
                });
            });

        // =====================================================================
        // 2. SUB-HEADER CONNECTION BAR (Matches `[Abrir video] file.mp4 ... 1920x1080 · 60 FPS`)
        // =====================================================================
        egui::TopBottomPanel::top("minimal_action_strip")
            .exact_height(44.0)
            .frame(
                egui::Frame::NONE
                    .fill(WIN_BG)
                    .stroke(Stroke::new(1.0_f32, WIN_DIVIDER))
                    .inner_margin(Margin::symmetric(16, 0)),
            )
            .show(ctx, |ui| {
                ui.horizontal_centered(|ui| {
                    match self.connect_mode {
                        ConnectMode::Usb => {
                            let usb = self.usb_monitor.state.read().clone();
                            if let Some(dev) = usb.devices.first() {
                                if accent_button(ui, "Conectar USB", Vec2::new(112.0, 28.0)).clicked() {
                                    self.connect_target(ConnectionTarget::Usb {
                                        device_id: dev.device_id,
                                        serial: dev.serial_number.clone(),
                                        port: DEFAULT_TCP_PORT,
                                    });
                                }
                                let short_s = &dev.serial_number[..dev.serial_number.len().min(12)];
                                ui.label(
                                    RichText::new(format!("iPhone detectado por cable ({short_s}…)"))
                                        .size(12.0)
                                        .color(WIN_TEXT_SEC),
                                );
                            } else if !usb.service_available {
                                ui.label(
                                    RichText::new("Driver USB Apple no activo · Instala iTunes/Dispositivos Apple o usa Wi-Fi LAN")
                                        .size(12.0)
                                        .color(WIN_WARN),
                                );
                            } else {
                                ui.label(
                                    RichText::new("Conecta tu iPhone por cable USB y abre OpenCamo en el teléfono")
                                        .size(12.0)
                                        .color(WIN_TEXT_SEC),
                                );
                            }
                        }
                        ConnectMode::Wifi => {
                            let enter_pressed;
                            if accent_button(ui, "Conectar LAN", Vec2::new(108.0, 28.0)).clicked() {
                                let ip = self.manual_ip.trim().to_string();
                                self.connect_target(ConnectionTarget::Wifi { addr: ip });
                            }

                            let resp = ui.add(
                                egui::TextEdit::singleline(&mut self.manual_ip)
                                    .desired_width(142.0)
                                    .hint_text("Ej: 192.168.1.177")
                                    .margin(Margin::symmetric(8, 5)),
                            );
                            enter_pressed = resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                            if enter_pressed {
                                let ip = self.manual_ip.trim().to_string();
                                self.connect_target(ConnectionTarget::Wifi { addr: ip });
                            }

                            if flat_button(
                                ui,
                                if self.auto_connect_lan { "Auto-LAN: ON" } else { "Auto-LAN: OFF" },
                                self.auto_connect_lan,
                            )
                            .clicked()
                            {
                                self.auto_connect_lan = !self.auto_connect_lan;
                                self.persist_now();
                            }

                            // Auto-discovered Router LAN iPhones
                            let found: Vec<_> = self.wifi_discovery.devices.read().values().cloned().collect();
                            if found.is_empty() {
                                ui.label(
                                    RichText::new("Escaneando tu Router LAN (PC por cable ↔ Router ↔ iPhone)…")
                                        .size(11.5)
                                        .color(WIN_TEXT_MUTED),
                                );
                            } else {
                                for d in &found {
                                    let btn_lbl = format!("{} ({})", d.device_name, d.ip);
                                    if flat_button(ui, &btn_lbl, false).clicked() {
                                        self.manual_ip = d.ip.to_string();
                                        self.connect_target(ConnectionTarget::Wifi {
                                            addr: format!("{}:{}", d.ip, d.port),
                                        });
                                    }
                                }
                            }
                        }
                    }

                    // Right-side live metrics readout (`1920x1080 · 60 FPS · 28.4 Mbps`)
                    ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                        let summary = if stats.connected {
                            format!(
                                "{}×{}  ·  {:.0} FPS  ·  {:.1} Mbps  ·  {:.0} ms  ·  Bat {:.0}%",
                                self.processed_dims.0,
                                self.processed_dims.1,
                                self.ui_fps,
                                stats.rx_mbps,
                                stats.rtt_ms,
                                tel.battery_level * 100.0
                            )
                        } else if self.test_mode_active {
                            format!(
                                "{}×{}  ·  {:.0} FPS  ·  Señal de prueba",
                                self.processed_dims.0, self.processed_dims.1, self.ui_fps
                            )
                        } else {
                            "Sin señal activa".to_string()
                        };
                        ui.label(RichText::new(summary).monospace().size(11.5).color(WIN_TEXT_SEC));
                    });
                });
            });

        // =====================================================================
        // 3. BOTTOM FOOTER BAR (Minimalist status + Disconnect button)
        // =====================================================================
        egui::TopBottomPanel::bottom("minimal_footer")
            .exact_height(30.0)
            .frame(
                egui::Frame::NONE
                    .fill(WIN_BG)
                    .stroke(Stroke::new(1.0_f32, WIN_DIVIDER))
                    .inner_margin(Margin::symmetric(16, 0)),
            )
            .show(ctx, |ui| {
                ui.horizontal_centered(|ui| {
                    let msg = if let Some((ref t, ts)) = self.toast_msg {
                        if ts.elapsed().as_secs() < 6 {
                            t.as_str()
                        } else {
                            stats.status_message.as_str()
                        }
                    } else {
                        stats.status_message.as_str()
                    };
                    let col = if msg.contains("Error") || msg.contains("No responde") || msg.contains("inválida") {
                        WIN_ERR
                    } else if stats.connected {
                        WIN_OK
                    } else {
                        WIN_TEXT_SEC
                    };
                    ui.label(RichText::new(msg).size(11.5).color(col));

                    ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                        if (self.client.is_some() || self.test_mode_active)
                            && flat_button(ui, "Desconectar", false).clicked()
                        {
                            // Pause auto-connect when user manually disconnects
                            self.auto_connect_lan = false;
                            self.disconnect_all();
                        }
                    });
                });
            });

        // =====================================================================
        // 4. RIGHT INSPECTOR PANEL (Flat `#1A1A1D` surface, 1px dividers, NO nested boxes!)
        // =====================================================================
        egui::SidePanel::right("minimal_inspector")
            .default_width(344.0)
            .min_width(310.0)
            .max_width(400.0)
            .frame(
                egui::Frame::NONE
                    .fill(WIN_PANEL)
                    .stroke(Stroke::new(1.0_f32, WIN_DIVIDER))
                    .inner_margin(Margin::symmetric(16, 12)),
            )
            .show(ctx, |ui| {
                segmented_tabs(
                    ui,
                    &mut self.right_tab,
                    &[
                        (RightTab::Camera, "Cámara iPhone"),
                        (RightTab::ManualPro, "Manual Pro"),
                        (RightTab::ColorOutput, "Color y Salida"),
                    ],
                );
                ui.add_space(8.0);

                egui::ScrollArea::vertical()
                    .auto_shrink([false; 2])
                    .show(ui, |ui| {
                        ui.spacing_mut().item_spacing.y = 7.0;
                        match self.right_tab {
                            RightTab::Camera => self.render_camera_inspector(ui, &tel),
                            RightTab::ManualPro => self.render_manual_inspector(ui),
                            RightTab::ColorOutput => self.render_color_output_inspector(ui, ctx),
                        }
                    });
            });

        // =====================================================================
        // 5. MAIN VIDEO STAGE (`#161618` frame + `#111113` canvas + inline bottom slider bar)
        // =====================================================================
        egui::CentralPanel::default()
            .frame(
                egui::Frame::NONE
                    .fill(WIN_BG)
                    .inner_margin(Margin::symmetric(16, 10)),
            )
            .show(ctx, |ui| {
                // Top sub-toolbar above canvas (matches `Encuadre manual ... Layout ▾ [Guardar preset]`)
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new("Monitor en directo")
                            .font(FontId::new(12.5, semibold()))
                            .color(WIN_TEXT),
                    );
                    ui.label(
                        RichText::new("·  Salida hacia webcam 'OpenCamo Studio'")
                            .size(11.5)
                            .color(WIN_TEXT_MUTED),
                    );

                    ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                        if flat_button(ui, "Guardar preset", false).clicked() {
                            self.persist_now();
                            self.set_toast("Configuración e IP guardadas");
                        }

                        egui::ComboBox::from_id_salt("top_preset_combo")
                            .selected_text(format!("Color: {}", self.active_preset_name))
                            .width(185.0)
                            .show_ui(ui, |ui| {
                                let presets: [(&str, ImageAdjustments); 5] = [
                                    ("Natural (Defecto)", ImageAdjustments::preset_neutral()),
                                    ("Cinema Warm", ImageAdjustments::preset_cinema_warm()),
                                    ("Clean Stream", ImageAdjustments::preset_clean_stream()),
                                    ("Moody Contrast", ImageAdjustments::preset_moody_contrast()),
                                    ("Cool Tech", ImageAdjustments::preset_cool_tech()),
                                ];
                                for (name, p) in presets {
                                    if ui
                                        .selectable_label(self.active_preset_name == name, name)
                                        .clicked()
                                    {
                                        self.active_preset_name = name.to_string();
                                        // Preserve current framing when changing color preset
                                        let (z, px, py, rot, fh, fv) = (
                                            self.adjustments.zoom,
                                            self.adjustments.pan_x,
                                            self.adjustments.pan_y,
                                            self.adjustments.rotation,
                                            self.adjustments.flip_h,
                                            self.adjustments.flip_v,
                                        );
                                        self.adjustments = p;
                                        self.adjustments.zoom = z;
                                        self.adjustments.pan_x = px;
                                        self.adjustments.pan_y = py;
                                        self.adjustments.rotation = rot;
                                        self.adjustments.flip_h = fh;
                                        self.adjustments.flip_v = fv;
                                    }
                                }
                            });
                    });
                });

                ui.add_space(6.0);

                // Video Canvas
                let full_rect = ui.available_rect_before_wrap();
                let bottom_controls_h = 34.0;
                let canvas_rect = Rect::from_min_max(
                    full_rect.min,
                    egui::pos2(
                        full_rect.max.x,
                        (full_rect.max.y - bottom_controls_h - 8.0).max(full_rect.min.y + 120.0),
                    ),
                );
                ui.allocate_rect(canvas_rect, egui::Sense::hover());

                ui.painter().rect(
                    canvas_rect,
                    CornerRadius::same(4),
                    WIN_CANVAS,
                    Stroke::new(1.0_f32, WIN_DIVIDER),
                    StrokeKind::Inside,
                );

                if let Some(ref tex) = self.preview_texture {
                    let sz = tex.size_vec2();
                    let fit = fit_aspect(canvas_rect.size() - Vec2::splat(8.0), sz.x / sz.y.max(1.0));
                    let img_rect = Rect::from_center_size(canvas_rect.center(), fit);

                    ui.painter().image(
                        tex.id(),
                        img_rect,
                        Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
                        Color32::WHITE,
                    );
                    if self.show_rule_of_thirds {
                        draw_rule_of_thirds(ui.painter(), img_rect);
                    }
                } else {
                    let c = canvas_rect.center();
                    ui.painter().text(
                        c - Vec2::new(0.0, 10.0),
                        egui::Align2::CENTER_CENTER,
                        "Sin señal de cámara",
                        FontId::new(15.0, semibold()),
                        WIN_TEXT_SEC,
                    );
                    ui.painter().text(
                        c + Vec2::new(0.0, 12.0),
                        egui::Align2::CENTER_CENTER,
                        "Conecta arriba por Cable USB o escribe solo la IP de tu iPhone (ej: 192.168.1.177)",
                        FontId::proportional(12.0),
                        WIN_TEXT_MUTED,
                    );
                }

                // Bottom Inline Zoom & Framing Strip (matches `Tamaño cámara ---●--- ... [Centrar]`)
                let strip_rect = Rect::from_min_max(
                    egui::pos2(full_rect.min.x, canvas_rect.max.y + 8.0),
                    full_rect.max,
                );
                ui.scope_builder(egui::UiBuilder::new().max_rect(strip_rect), |ui| {
                    ui.horizontal_centered(|ui| {
                        let z_str = format!("{:.2}x", self.adjustments.zoom);
                        ui.scope(|ui| {
                            ui.set_max_width((ui.available_width() - 290.0).max(180.0));
                            inline_slider(
                                ui,
                                "Zoom cámara",
                                &z_str,
                                &mut self.adjustments.zoom,
                                1.0..=4.0,
                                false,
                            );
                        });

                        ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                            if flat_button(ui, "Centrar", false).clicked() {
                                self.adjustments.zoom = 1.0;
                                self.adjustments.pan_x = 0.0;
                                self.adjustments.pan_y = 0.0;
                                self.adjustments.rotation = Rotation::Deg0;
                            }
                            if flat_button(
                                ui,
                                &format!("Rotar {}", self.adjustments.rotation.label()),
                                self.adjustments.rotation != Rotation::Deg0,
                            )
                            .clicked()
                            {
                                self.adjustments.rotation = match self.adjustments.rotation {
                                    Rotation::Deg0 => Rotation::Deg90,
                                    Rotation::Deg90 => Rotation::Deg180,
                                    Rotation::Deg180 => Rotation::Deg270,
                                    Rotation::Deg270 => Rotation::Deg0,
                                };
                            }
                            if flat_button(ui, "Espejo", self.adjustments.flip_h).clicked() {
                                self.adjustments.flip_h = !self.adjustments.flip_h;
                            }
                            if flat_button(ui, "Grid 3×3", self.show_rule_of_thirds).clicked() {
                                self.show_rule_of_thirds = !self.show_rule_of_thirds;
                            }
                        });
                    });
                });
            });
    }
}

impl OpenCamoApp {
    fn render_camera_inspector(&mut self, ui: &mut egui::Ui, tel: &DeviceTelemetry) {
        section_title(ui, "Lente físico");
        ui.horizontal_wrapped(|ui| {
            for lens in &tel.lenses {
                let sel = self.selected_lens == lens.id;
                if flat_button(ui, &lens.name, sel).clicked() {
                    self.selected_lens = lens.id.clone();
                    self.send_cmd(CameraControlCommand {
                        lens_id: Some(lens.id.clone()),
                        ..Default::default()
                    });
                }
            }
        });

        divider_h(ui);
        section_title(ui, "Formato y calidad");

        let mut fmt_changed = false;
        fmt_changed |= segmented_tabs(
            ui,
            &mut self.res_preset,
            &[
                (ResolutionPreset::Hd720, ResolutionPreset::Hd720.short_label()),
                (ResolutionPreset::Fhd1080, ResolutionPreset::Fhd1080.short_label()),
                (ResolutionPreset::Uhd4k, ResolutionPreset::Uhd4k.short_label()),
            ],
        );
        fmt_changed |= segmented_tabs(
            ui,
            &mut self.target_fps,
            &[(24, "24 FPS"), (30, "30 FPS"), (60, "60 FPS")],
        );
        fmt_changed |= segmented_tabs(
            ui,
            &mut self.target_codec,
            &[(VideoCodec::H264, "H.264 (Rápido)"), (VideoCodec::Hevc, "HEVC (4K)")],
        );

        let br_t = format!("{:.0} Mbps", self.target_bitrate_mbps);
        if inline_slider(
            ui,
            "Bitrate",
            &br_t,
            &mut self.target_bitrate_mbps,
            6.0..=80.0,
            false,
        ) {
            self.send_cmd(CameraControlCommand {
                bitrate_mbps: Some(self.target_bitrate_mbps.round() as u32),
                ..Default::default()
            });
        }

        let iz_t = format!("{:.2}x", self.iphone_zoom);
        if inline_slider(ui, "Zoom óptico", &iz_t, &mut self.iphone_zoom, 1.0..=8.0, false) {
            self.send_cmd(CameraControlCommand {
                zoom: Some(self.iphone_zoom),
                ..Default::default()
            });
        }

        let fl_t = format!("{:.0}%", self.torch_level * 100.0);
        if inline_slider(ui, "Linterna", &fl_t, &mut self.torch_level, 0.0..=1.0, false) {
            self.send_cmd(CameraControlCommand {
                torch_level: Some(self.torch_level),
                ..Default::default()
            });
        }

        if minimal_toggle_row(ui, "HDR 10-bit (HEVC)", None, &mut self.hdr_10bit) {
            fmt_changed = true;
        }
        if fmt_changed {
            self.restart_decoder_for_format();
        }

        divider_h(ui);
        section_title(ui, "Sensor y pantalla");

        ui.horizontal(|ui| {
            ui.label(RichText::new("Orientación").size(11.5).color(WIN_TEXT_SEC));
            ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                egui::ComboBox::from_id_salt("min_orient")
                    .selected_text(&self.orientation)
                    .width(170.0)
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
            });
        });

        ui.horizontal(|ui| {
            ui.label(RichText::new("Estabilización").size(11.5).color(WIN_TEXT_SEC));
            ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                egui::ComboBox::from_id_salt("min_stab")
                    .selected_text(&self.stabilization)
                    .width(170.0)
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
            });
        });

        if minimal_toggle_row(
            ui,
            "Ahorro OLED en iPhone",
            Some("Apaga pantalla del celular sin cortar video"),
            &mut self.dim_screen,
        ) {
            self.send_cmd(CameraControlCommand {
                dim_screen: Some(self.dim_screen),
                ..Default::default()
            });
        }

        divider_h(ui);

        // Bottom signature action stack (matches Shorts Studio 4K bottom buttons!)
        let full_w = ui.available_width();
        if self.client.is_some()
            && ui
                .add_sized(
                    [full_w, 32.0],
                    egui::Button::new(RichText::new("Forzar Keyframe HD").color(WIN_TEXT))
                        .fill(WIN_CONTROL)
                        .stroke(Stroke::new(1.0_f32, WIN_BORDER))
                        .corner_radius(CornerRadius::same(6)),
                )
                .clicked()
        {
            self.send_cmd(CameraControlCommand {
                request_keyframe: Some(true),
                ..Default::default()
            });
            self.set_toast("Keyframe IDR solicitado");
        }

        let webcam_btn_txt = if !self.vcam_driver_installed {
            "Instalar Webcam 'OpenCamo Studio'"
        } else if self.virtual_cam.is_some() {
            "Webcam 'OpenCamo Studio' Activa ✓"
        } else {
            "Activar Webcam 'OpenCamo Studio'"
        };

        if accent_button(ui, webcam_btn_txt, Vec2::new(full_w, 34.0)).clicked() {
            if !self.vcam_driver_installed {
                if let Ok(()) = install_opencamo_webcam_driver() {
                    self.vcam_driver_installed = is_virtual_cam_driver_installed();
                    self.set_virtual_cam(true);
                }
            } else {
                let on = self.virtual_cam.is_some();
                self.set_virtual_cam(!on);
            }
        }
    }

    fn render_manual_inspector(&mut self, ui: &mut egui::Ui) {
        section_title(ui, "Enfoque");
        let mut fm = mode_to_idx(&self.focus_mode);
        if segmented_tabs(ui, &mut fm, &[(0, "Auto"), (1, "Fijo"), (2, "Manual")]) {
            self.focus_mode = idx_to_mode(fm).to_string();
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
            let ft = format!("{:.2}", self.focus_pos);
            if inline_slider(ui, "Distancia", &ft, &mut self.focus_pos, 0.0..=1.0, false) {
                self.send_cmd(CameraControlCommand {
                    focus_mode: Some("manual".to_string()),
                    focus_position: Some(self.focus_pos),
                    ..Default::default()
                });
            }
        }

        divider_h(ui);
        section_title(ui, "Exposición");
        let mut em = mode_to_idx(&self.exposure_mode);
        if segmented_tabs(ui, &mut em, &[(0, "Auto"), (1, "Fija"), (2, "Manual")]) {
            self.exposure_mode = idx_to_mode(em).to_string();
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
            let it = format!("{:.0}", self.iso);
            if inline_slider(ui, "ISO", &it, &mut self.iso, 32.0..=3200.0, true) {
                self.send_cmd(CameraControlCommand {
                    exposure_mode: Some("manual".to_string()),
                    iso: Some(self.iso),
                    shutter_denominator: Some(self.shutter_denom),
                    ..Default::default()
                });
            }
            let st = format!("1/{:.0}s", self.shutter_denom);
            if inline_slider(ui, "Obturador", &st, &mut self.shutter_denom, 24.0..=2000.0, true) {
                self.send_cmd(CameraControlCommand {
                    exposure_mode: Some("manual".to_string()),
                    iso: Some(self.iso),
                    shutter_denominator: Some(self.shutter_denom),
                    ..Default::default()
                });
            }
            ui.horizontal(|ui| {
                for d in [48.0, 60.0, 120.0, 240.0] {
                    if flat_button(ui, &format!("1/{d:.0}s"), (self.shutter_denom - d).abs() < 1.0)
                        .clicked()
                    {
                        self.shutter_denom = d;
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
            let evt = format!("{:+.1} EV", self.exposure_bias);
            if inline_slider(ui, "Compensar", &evt, &mut self.exposure_bias, -2.0..=2.0, false) {
                self.send_cmd(CameraControlCommand {
                    exposure_bias: Some(self.exposure_bias),
                    ..Default::default()
                });
            }
        }

        divider_h(ui);
        section_title(ui, "Balance de blancos");
        let mut wm = mode_to_idx(&self.wb_mode);
        if segmented_tabs(ui, &mut wm, &[(0, "Auto"), (1, "Fijo"), (2, "Manual")]) {
            self.wb_mode = idx_to_mode(wm).to_string();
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
            let mut ch = false;
            let kt = format!("{:.0}K", self.wb_temp);
            ch |= inline_slider(ui, "Kelvin", &kt, &mut self.wb_temp, 2500.0..=8000.0, false);
            let tt = format!("{:+.0}", self.wb_tint);
            ch |= inline_slider(ui, "Tinte", &tt, &mut self.wb_tint, -150.0..=150.0, false);
            if ch {
                self.send_cmd(CameraControlCommand {
                    wb_mode: Some("manual".to_string()),
                    wb_temperature: Some(self.wb_temp),
                    wb_tint: Some(self.wb_tint),
                    ..Default::default()
                });
            }
        }
    }

    fn render_color_output_inspector(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        section_title(ui, "Color y encuadre (PC)");

        let px = format!("{:+.2}", self.adjustments.pan_x);
        inline_slider(ui, "Pan X", &px, &mut self.adjustments.pan_x, -1.0..=1.0, false);
        let py = format!("{:+.2}", self.adjustments.pan_y);
        inline_slider(ui, "Pan Y", &py, &mut self.adjustments.pan_y, -1.0..=1.0, false);

        let ex = format!("{:+.2}", self.adjustments.exposure);
        inline_slider(ui, "Exposición", &ex, &mut self.adjustments.exposure, -1.0..=1.0, false);
        let co = format!("{:.2}", self.adjustments.contrast);
        inline_slider(ui, "Contraste", &co, &mut self.adjustments.contrast, 0.5..=2.0, false);
        let sa = format!("{:.2}", self.adjustments.saturation);
        inline_slider(ui, "Saturación", &sa, &mut self.adjustments.saturation, 0.0..=2.0, false);
        let te = format!("{:+.2}", self.adjustments.temperature);
        inline_slider(ui, "Calidez", &te, &mut self.adjustments.temperature, -1.0..=1.0, false);
        let ti = format!("{:+.2}", self.adjustments.tint);
        inline_slider(ui, "Tinte", &ti, &mut self.adjustments.tint, -1.0..=1.0, false);
        let ga = format!("{:.2}", self.adjustments.gamma);
        inline_slider(ui, "Gamma", &ga, &mut self.adjustments.gamma, 0.5..=2.0, false);
        let vi = format!("{:.0}%", self.adjustments.vignette * 100.0);
        inline_slider(ui, "Viñeta", &vi, &mut self.adjustments.vignette, 0.0..=1.0, false);

        if flat_button(ui, "Restablecer color", false).clicked() {
            self.adjustments = ImageAdjustments::default();
            self.active_preset_name = "Natural (Defecto)".to_string();
        }

        divider_h(ui);
        section_title(ui, "Salidas de estudio");

        let mut vc_on = self.virtual_cam.is_some();
        let vc_sub = match &self.virtual_cam {
            Some(vc) => format!("Visible como 'OpenCamo Studio' ({} frames)", vc.frames_sent),
            None => "OBS, Discord, Zoom, Chrome".to_string(),
        };
        if minimal_toggle_row(ui, "Webcam 'OpenCamo Studio'", Some(&vc_sub), &mut vc_on) {
            self.set_virtual_cam(vc_on);
        }
        if self.vcam_driver_installed && flat_button(ui, "Desinstalar driver webcam", false).clicked()
        {
            self.virtual_cam = None;
            if uninstall_opencamo_webcam_driver().is_ok() {
                self.vcam_driver_installed = false;
            }
        }

        let mut srt_on = self.obs_output.is_some();
        if minimal_toggle_row(ui, "Stream SRT directo a OBS", None, &mut srt_on) {
            self.set_obs_output(srt_on);
        }
        if srt_on {
            let url = format!("srt://127.0.0.1:{}?mode=caller&latency=20", self.obs_port);
            if flat_button(ui, "Copiar URL SRT", false).clicked() {
                ctx.copy_text(url);
                self.set_toast("URL SRT copiada");
            }
        }

        divider_h(ui);
        ui.horizontal(|ui| {
            ui.label(RichText::new("Decodificador").size(11.5).color(WIN_TEXT_SEC));
            ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                egui::ComboBox::from_id_salt("min_hwaccel")
                    .selected_text(self.hwaccel.label())
                    .width(180.0)
                    .show_ui(ui, |ui| {
                        for m in [
                            HwAccelMode::Cuda,
                            HwAccelMode::D3d11va,
                            HwAccelMode::Auto,
                            HwAccelMode::Cpu,
                        ] {
                            ui.selectable_value(&mut self.hwaccel, m, m.label());
                        }
                    });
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
    let w = avail.x.max(1.0);
    let h = avail.y.max(1.0);
    if w / h > aspect {
        Vec2::new(h * aspect, h)
    } else {
        Vec2::new(w, w / aspect)
    }
}

fn draw_rule_of_thirds(painter: &egui::Painter, rect: Rect) {
    let stroke = Stroke::new(1.0_f32, Color32::from_rgba_unmultiplied(255, 255, 255, 70));
    for i in 1..=2 {
        let f = i as f32 / 3.0;
        let x = rect.left() + rect.width() * f;
        let y = rect.top() + rect.height() * f;
        painter.line_segment([egui::pos2(x, rect.top()), egui::pos2(x, rect.bottom())], stroke);
        painter.line_segment([egui::pos2(rect.left(), y), egui::pos2(rect.right(), y)], stroke);
    }
}

fn config_file_path() -> Option<std::path::PathBuf> {
    let dirs = directories::ProjectDirs::from("io", "opencamo", "OpenCamoStudio")?;
    Some(dirs.config_dir().join("config.json"))
}

fn save_config(cfg: &PersistedConfig) -> anyhow::Result<()> {
    let path = config_file_path().ok_or_else(|| anyhow::anyhow!("No config directory"))?;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(path, serde_json::to_string_pretty(cfg)?)?;
    Ok(())
}

fn load_config() -> Option<PersistedConfig> {
    let path = config_file_path()?;
    serde_json::from_str(&std::fs::read_to_string(path).ok()?).ok()
}
