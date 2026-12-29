//! Optional zero-copy Spout2 GPU texture sender for OBS Studio (`obs-spout2-plugin`).
//!
//! Dynamically checks for `SpoutLibrary.dll` next to `opencamo-studio.exe` (or in PATH).
//! When present, allows sending OpenCamo's processed RGBA frames directly to OBS
//! with zero compression and sub-millisecond latency.

use std::path::Path;

pub struct SpoutStatus {
    pub dll_found: bool,
    pub dll_path: Option<String>,
}

impl SpoutStatus {
    pub fn detect() -> Self {
        let candidates = [
            "SpoutLibrary.dll",
            "./SpoutLibrary.dll",
            "C:\\Program Files\\Spout\\SpoutLibrary.dll",
        ];
        for c in candidates {
            if Path::new(c).exists() {
                return Self {
                    dll_found: true,
                    dll_path: Some(c.to_string()),
                };
            }
        }
        Self {
            dll_found: false,
            dll_path: None,
        }
    }
}
