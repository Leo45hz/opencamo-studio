#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod net;
mod output;
mod protocol;
mod ui;
mod usb;
mod video;

use eframe::egui;

fn main() -> eframe::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info")),
        )
        .init();

    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("OpenCamo Studio")
            .with_inner_size([1380.0, 840.0])
            .with_min_inner_size([980.0, 640.0]),
        ..Default::default()
    };

    eframe::run_native(
        "OpenCamo Studio",
        options,
        Box::new(|cc| Ok(Box::new(ui::OpenCamoApp::new(cc)))),
    )
}
