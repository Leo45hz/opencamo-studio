use crate::protocol::{
    read_message, write_control, write_ping, CameraControlCommand, DeviceTelemetry,
    DiscoveryBeacon, FrameMessage, VideoPacket, DEFAULT_DISCOVERY_PORT, DEFAULT_TCP_PORT,
    DEFAULT_USB_LOOPBACK_PORT,
};
use crate::usb::connect_usb_port;
use anyhow::{Context, Result};
use crossbeam_channel::{bounded, Receiver, Sender};
use parking_lot::RwLock;
use std::collections::HashMap;
use std::net::{IpAddr, SocketAddr, TcpStream, UdpSocket};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

#[derive(Debug, Clone)]
pub struct DiscoveredWifiDevice {
    pub ip: IpAddr,
    pub port: u16,
    pub device_name: String,
    pub model: String,
    pub last_seen: Instant,
}

pub struct WifiDiscovery {
    pub devices: Arc<RwLock<HashMap<IpAddr, DiscoveredWifiDevice>>>,
    hint_ip: Arc<RwLock<Option<String>>>,
    stop: Arc<AtomicBool>,
}

impl WifiDiscovery {
    pub fn start(initial_hint_ip: Option<String>) -> Self {
        let devices = Arc::new(RwLock::new(HashMap::new()));
        let hint_ip = Arc::new(RwLock::new(initial_hint_ip));
        let stop = Arc::new(AtomicBool::new(false));

        let devices_bg = Arc::clone(&devices);
        let stop_bg = Arc::clone(&stop);

        std::thread::Builder::new()
            .name("opencamo-wifi-discovery".to_string())
            .spawn(move || {
                let bind_addr = format!("0.0.0.0:{DEFAULT_DISCOVERY_PORT}");
                let Ok(sock) = UdpSocket::bind(&bind_addr) else {
                    tracing::warn!("Could not bind UDP discovery socket on {bind_addr}");
                    return;
                };
                let _ = sock.set_read_timeout(Some(Duration::from_millis(500)));

                let mut buf = [0u8; 2048];
                while !stop_bg.load(Ordering::Relaxed) {
                    if let Ok((n, src)) = sock.recv_from(&mut buf) {
                        if let Ok(beacon) = serde_json::from_slice::<DiscoveryBeacon>(&buf[..n]) {
                            if beacon.app == "OpenCamo" {
                                let mut map = devices_bg.write();
                                map.insert(
                                    src.ip(),
                                    DiscoveredWifiDevice {
                                        ip: src.ip(),
                                        port: beacon.port,
                                        device_name: beacon.device_name,
                                        model: beacon.model,
                                        last_seen: Instant::now(),
                                    },
                                );
                            }
                        }
                    }

                    // Prune stale devices (> 8 seconds silent)
                    let mut map = devices_bg.write();
                    map.retain(|_, d| d.last_seen.elapsed() < Duration::from_secs(8));
                }
            })
            .ok();

        // Active TCP Router-LAN scanner (finds iPhone across Ethernet<->Router<->Wi-Fi in <300ms!)
        let devices_scan = Arc::clone(&devices);
        let hint_scan = Arc::clone(&hint_ip);
        let stop_scan = Arc::clone(&stop);
        std::thread::Builder::new()
            .name("opencamo-lan-scanner".to_string())
            .spawn(move || {
                while !stop_scan.load(Ordering::Relaxed) {
                    let hint = hint_scan.read().clone();
                    if let Some(found_ip) = fast_scan_local_subnet(DEFAULT_TCP_PORT, hint.as_deref()) {
                        let mut map = devices_scan.write();
                        map.entry(found_ip)
                            .or_insert_with(|| DiscoveredWifiDevice {
                                ip: found_ip,
                                port: DEFAULT_TCP_PORT,
                                device_name: "iPhone en Red Local".to_string(),
                                model: "iPhone".to_string(),
                                last_seen: Instant::now(),
                            })
                            .last_seen = Instant::now();
                    }
                    for _ in 0..30 {
                        if stop_scan.load(Ordering::Relaxed) {
                            return;
                        }
                        std::thread::sleep(Duration::from_millis(100));
                    }
                }
            })
            .ok();

        Self {
            devices,
            hint_ip,
            stop,
        }
    }

    pub fn set_hint_ip(&self, ip: String) {
        *self.hint_ip.write() = Some(ip);
    }
}

impl Drop for WifiDiscovery {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConnectionTarget {
    Usb { device_id: i64, serial: String, port: u16 },
    Wifi { addr: String },
}

#[derive(Debug, Clone)]
pub struct LinkStats {
    pub connected: bool,
    pub transport_label: String,
    pub rtt_ms: f32,
    pub rx_mbps: f32,
    pub rx_fps: f32,
    pub status_message: String,
}

impl Default for LinkStats {
    fn default() -> Self {
        Self {
            connected: false,
            transport_label: "Sin conexión".to_string(),
            rtt_ms: 0.0,
            rx_mbps: 0.0,
            rx_fps: 0.0,
            status_message: "Listo para conectar (USB o Wi-Fi)".to_string(),
        }
    }
}

pub struct StreamClient {
    cmd_tx: Sender<CameraControlCommand>,
    stop: Arc<AtomicBool>,
    pub stats: Arc<RwLock<LinkStats>>,
    pub telemetry: Arc<RwLock<DeviceTelemetry>>,
}

impl StreamClient {
    pub fn connect(
        target: ConnectionTarget,
        video_tx: Sender<VideoPacket>,
        telemetry: Arc<RwLock<DeviceTelemetry>>,
        stats: Arc<RwLock<LinkStats>>,
    ) -> Result<Self> {
        let (stream, label) = match &target {
            ConnectionTarget::Usb {
                device_id,
                serial,
                port,
            } => {
                // Try dedicated 127.0.0.1 POSIX USB loopback port (54323) first, then NWListener port (54321)
                let s = match connect_usb_port(*device_id, DEFAULT_USB_LOOPBACK_PORT) {
                    Ok(sock) => sock,
                    Err(_) => connect_usb_port(*device_id, *port)?,
                };
                (s, format!("USB ({})", &serial[..serial.len().min(8)]))
            }
            ConnectionTarget::Wifi { addr } => {
                let normalized = normalize_host_port(addr, DEFAULT_TCP_PORT);
                let parsed: SocketAddr = normalized
                    .parse()
                    .with_context(|| format!("IP inválida: '{addr}' (ejemplo: 192.168.1.177)"))?;
                let s = TcpStream::connect_timeout(&parsed, Duration::from_secs(3))
                    .with_context(|| format!("No responde el iPhone en {normalized} (abre OpenCamo en el iPhone)"))?;
                let _ = s.set_nodelay(true);
                s.set_read_timeout(Some(Duration::from_secs(5)))?;
                s.set_write_timeout(Some(Duration::from_secs(3)))?;
                (s, format!("Red Local ({})", parsed.ip()))
            }
        };

        let mut writer = stream.try_clone().context("cloning TCP stream")?;
        let mut reader = stream;

        let (cmd_tx, cmd_rx): (Sender<CameraControlCommand>, Receiver<CameraControlCommand>) =
            bounded(64);
        let stop = Arc::new(AtomicBool::new(false));

        {
            let mut st = stats.write();
            st.connected = true;
            st.transport_label = label.clone();
            st.status_message = format!("Conectado vía {label}");
        }

        // Request an immediate IDR keyframe on connect
        let _ = cmd_tx.try_send(CameraControlCommand {
            request_keyframe: Some(true),
            ..Default::default()
        });

        // Writer + Heartbeat thread
        let stop_w = Arc::clone(&stop);
        let stats_w = Arc::clone(&stats);
        std::thread::Builder::new()
            .name("opencamo-net-writer".to_string())
            .spawn(move || {
                let mut last_ping = Instant::now();
                while !stop_w.load(Ordering::Relaxed) {
                    match cmd_rx.recv_timeout(Duration::from_millis(100)) {
                        Ok(cmd) => {
                            if let Err(e) = write_control(&mut writer, &cmd) {
                                tracing::warn!("Error sending control command: {e}");
                                stop_w.store(true, Ordering::Relaxed);
                                break;
                            }
                        }
                        Err(crossbeam_channel::RecvTimeoutError::Timeout) => {}
                        Err(crossbeam_channel::RecvTimeoutError::Disconnected) => break,
                    }

                    if last_ping.elapsed() >= Duration::from_secs(2) {
                        let now_us = now_micros();
                        if let Err(e) = write_ping(&mut writer, now_us) {
                            tracing::warn!("Ping failed: {e}");
                            stop_w.store(true, Ordering::Relaxed);
                            break;
                        }
                        last_ping = Instant::now();
                    }
                }
                let mut st = stats_w.write();
                st.connected = false;
            })
            .ok();

        // Reader thread
        let stop_r = Arc::clone(&stop);
        let stats_r = Arc::clone(&stats);
        let tel_r = Arc::clone(&telemetry);
        std::thread::Builder::new()
            .name("opencamo-net-reader".to_string())
            .spawn(move || {
                let mut bytes_window = 0usize;
                let mut frames_window = 0u32;
                let mut window_start = Instant::now();

                while !stop_r.load(Ordering::Relaxed) {
                    match read_message(&mut reader) {
                        Ok(FrameMessage::Video(pkt)) => {
                            bytes_window += pkt.annex_b.len();
                            frames_window += 1;
                            // Drop oldest if decoder is congested instead of building lag!
                            let _ = video_tx.try_send(pkt);

                            let elapsed = window_start.elapsed().as_secs_f32();
                            if elapsed >= 1.0 {
                                let mut st = stats_r.write();
                                st.rx_mbps = (bytes_window as f32 * 8.0) / (elapsed * 1_000_000.0);
                                st.rx_fps = frames_window as f32 / elapsed;
                                bytes_window = 0;
                                frames_window = 0;
                                window_start = Instant::now();
                            }
                        }
                        Ok(FrameMessage::Telemetry(t)) => {
                            *tel_r.write() = t;
                        }
                        Ok(FrameMessage::PingPong(sent_us)) => {
                            let now_us = now_micros();
                            if now_us >= sent_us {
                                let rtt_ms = (now_us - sent_us) as f32 / 1000.0;
                                stats_r.write().rtt_ms = rtt_ms;
                            }
                        }
                        Ok(FrameMessage::Audio(_)) | Ok(FrameMessage::Control(_)) => {}
                        Err(e) => {
                            let is_timeout = e
                                .downcast_ref::<std::io::Error>()
                                .map(|ioe| {
                                    ioe.kind() == std::io::ErrorKind::TimedOut
                                        || ioe.kind() == std::io::ErrorKind::WouldBlock
                                })
                                .unwrap_or(false);
                            if is_timeout {
                                continue;
                            }
                            if !stop_r.load(Ordering::Relaxed) {
                                let mut st = stats_r.write();
                                st.connected = false;
                                st.status_message = format!("Conexión cerrada: {e}");
                            }
                            stop_r.store(true, Ordering::Relaxed);
                            break;
                        }
                    }
                }
            })
            .ok();

        Ok(Self {
            cmd_tx,
            stop,
            stats,
            telemetry,
        })
    }

    pub fn send_command(&self, cmd: CameraControlCommand) {
        let _ = self.cmd_tx.try_send(cmd);
    }

    pub fn disconnect(&self) {
        self.stop.store(true, Ordering::Relaxed);
        let mut st = self.stats.write();
        st.connected = false;
        st.rx_fps = 0.0;
        st.rx_mbps = 0.0;
        st.status_message = "Desconectado".to_string();
    }
}

impl Drop for StreamClient {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

fn now_micros() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_micros() as u64)
        .unwrap_or(0)
}

/// Accepts bare IPv4 like `192.168.1.177` (auto-appending `:54321`) or full `192.168.1.177:54321`.
pub fn normalize_host_port(input: &str, default_port: u16) -> String {
    let trimmed = input.trim();
    if trimmed.contains(':') {
        trimmed.to_string()
    } else {
        format!("{trimmed}:{default_port}")
    }
}

/// Scans the PC's Router LAN /24 subnets (Ethernet <-> Router <-> iPhone Wi-Fi, plus USB Ethernet 172.20.10.1)
/// checking `hint_ip` first in 60ms so Router LAN reconnects are instantaneous.
fn fast_scan_local_subnet(port: u16, hint_ip: Option<&str>) -> Option<IpAddr> {
    // 0) Fast-check saved last IP (e.g. 192.168.1.177) in 70ms!
    if let Some(h) = hint_ip {
        let norm = normalize_host_port(h, port);
        if let Ok(sa) = norm.parse::<SocketAddr>() {
            if TcpStream::connect_timeout(&sa, Duration::from_millis(75)).is_ok() {
                return Some(sa.ip());
            }
        }
    }

    // 1) Check iPhone USB Personal Hotspot Ethernet gateway (172.20.10.1)
    if let Ok(hotspot) = format!("172.20.10.1:{port}").parse::<SocketAddr>() {
        if TcpStream::connect_timeout(&hotspot, Duration::from_millis(60)).is_ok() {
            return Some(hotspot.ip());
        }
    }

    // 2) Discover all active local IPv4 /24 prefixes (handles dual Ethernet + Hotspot adapters!)
    let mut prefixes: Vec<[u8; 3]> = Vec::new();
    let mut self_hosts: Vec<[u8; 4]> = Vec::new();
    for route_target in ["192.168.1.1:80", "192.168.0.1:80", "10.0.0.1:80", "8.8.8.8:80"] {
        if let Ok(probe) = UdpSocket::bind("0.0.0.0:0") {
            if probe.connect(route_target).is_ok() {
                if let Ok(local_sa) = probe.local_addr() {
                    if let IpAddr::V4(v4) = local_sa.ip() {
                        let o = v4.octets();
                        if o[0] != 127 && o[0] != 169 {
                            let p = [o[0], o[1], o[2]];
                            if !prefixes.contains(&p) {
                                prefixes.push(p);
                                self_hosts.push(o);
                            }
                        }
                    }
                }
            }
        }
    }

    let found = Arc::new(RwLock::new(None::<IpAddr>));
    let mut handles = Vec::new();

    for (idx, prefix) in prefixes.iter().enumerate() {
        let my_last = self_hosts.get(idx).map(|o| o[3]).unwrap_or(0);
        for chunk_start in (1u8..=254).step_by(32) {
            if found.read().is_some() {
                break;
            }
            let chunk_end = chunk_start.saturating_add(31).min(254);
            for host in chunk_start..=chunk_end {
                if host == my_last {
                    continue;
                }
                let found_c = Arc::clone(&found);
                let target = SocketAddr::from(([prefix[0], prefix[1], prefix[2], host], port));
                handles.push(std::thread::spawn(move || {
                    if found_c.read().is_some() {
                        return;
                    }
                    if TcpStream::connect_timeout(&target, Duration::from_millis(95)).is_ok() {
                        *found_c.write() = Some(target.ip());
                    }
                }));
            }
            for h in handles.drain(..) {
                let _ = h.join();
            }
        }
        if found.read().is_some() {
            break;
        }
    }

    let res = *found.read();
    res
}
