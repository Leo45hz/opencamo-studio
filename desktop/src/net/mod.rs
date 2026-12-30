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
use std::net::{IpAddr, Shutdown, SocketAddr, TcpStream, UdpSocket};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

#[derive(Debug, Clone)]
pub struct DiscoveredLanDevice {
    pub ip: IpAddr,
    pub port: u16,
    pub device_name: String,
    pub last_seen: Instant,
}

/// Passive, zero-interference LAN listener + on-demand-only manual scanner.
/// NEVER scans in a background loop, so it NEVER causes 3-second router/Wi-Fi stutters!
pub struct LanDiscovery {
    pub devices: Arc<RwLock<HashMap<IpAddr, DiscoveredLanDevice>>>,
    pub scanning: Arc<AtomicBool>,
    pub paused: Arc<AtomicBool>,
    stop: Arc<AtomicBool>,
}

impl LanDiscovery {
    pub fn start() -> Self {
        let devices = Arc::new(RwLock::new(HashMap::new()));
        let scanning = Arc::new(AtomicBool::new(false));
        let paused = Arc::new(AtomicBool::new(false));
        let stop = Arc::new(AtomicBool::new(false));

        let devices_bg = Arc::clone(&devices);
        let paused_bg = Arc::clone(&paused);
        let stop_bg = Arc::clone(&stop);

        // Passive UDP listener only (zero outgoing packets, zero network load)
        std::thread::Builder::new()
            .name("opencamo-lan-udp".to_string())
            .spawn(move || {
                let bind_addr = format!("0.0.0.0:{DEFAULT_DISCOVERY_PORT}");
                let Ok(sock) = UdpSocket::bind(&bind_addr) else {
                    return;
                };
                let _ = sock.set_read_timeout(Some(Duration::from_millis(500)));

                let mut buf = [0u8; 1024];
                while !stop_bg.load(Ordering::Relaxed) {
                    if paused_bg.load(Ordering::Relaxed) {
                        std::thread::sleep(Duration::from_millis(400));
                        continue;
                    }
                    if let Ok((n, src)) = sock.recv_from(&mut buf) {
                        if let Ok(beacon) = serde_json::from_slice::<DiscoveryBeacon>(&buf[..n]) {
                            if beacon.app == "OpenCamo" {
                                devices_bg.write().insert(
                                    src.ip(),
                                    DiscoveredLanDevice {
                                        ip: src.ip(),
                                        port: beacon.port,
                                        device_name: beacon.device_name,
                                        last_seen: Instant::now(),
                                    },
                                );
                            }
                        }
                    }
                    devices_bg
                        .write()
                        .retain(|_, d| d.last_seen.elapsed() < Duration::from_secs(12));
                }
            })
            .ok();

        Self {
            devices,
            scanning,
            paused,
            stop,
        }
    }

    /// Runs a single, one-shot pure-LAN IP scan ONLY when the user explicitly clicks "Buscar IP"
    /// and ONLY when not currently streaming. Pure offline LAN (zero internet IPs!).
    pub fn trigger_one_shot_scan(&self, hint_ip: Option<String>) {
        if self.scanning.swap(true, Ordering::SeqCst) || self.paused.load(Ordering::Relaxed) {
            return;
        }
        let devices = Arc::clone(&self.devices);
        let scanning = Arc::clone(&self.scanning);

        std::thread::Builder::new()
            .name("opencamo-lan-oneshot".to_string())
            .spawn(move || {
                if let Some(ip) = scan_offline_lan_once(DEFAULT_TCP_PORT, hint_ip.as_deref()) {
                    devices.write().insert(
                        ip,
                        DiscoveredLanDevice {
                            ip,
                            port: DEFAULT_TCP_PORT,
                            device_name: "iPhone LAN".to_string(),
                            last_seen: Instant::now(),
                        },
                    );
                }
                scanning.store(false, Ordering::SeqCst);
            })
            .ok();
    }
}

impl Drop for LanDiscovery {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConnectionTarget {
    Usb {
        device_id: i64,
        serial: String,
        port: u16,
    },
    Lan {
        addr: String,
    },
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
            transport_label: "Desconectado".to_string(),
            rtt_ms: 0.0,
            rx_mbps: 0.0,
            rx_fps: 0.0,
            status_message: "Listo — Conecta por IP de Red Local o Cable USB.".to_string(),
        }
    }
}

pub struct StreamClient {
    cmd_tx: Sender<CameraControlCommand>,
    raw_stream: TcpStream,
    stop: Arc<AtomicBool>,
    pub stats: Arc<RwLock<LinkStats>>,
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
                let s = match connect_usb_port(*device_id, DEFAULT_USB_LOOPBACK_PORT) {
                    Ok(sock) => sock,
                    Err(_) => connect_usb_port(*device_id, *port)?,
                };
                let _ = s.set_nodelay(true);
                (s, format!("USB · {}", &serial[..serial.len().min(8)]))
            }
            ConnectionTarget::Lan { addr } => {
                let normalized = normalize_host_port(addr, DEFAULT_TCP_PORT);
                let parsed: SocketAddr = normalized
                    .parse()
                    .with_context(|| format!("IP inválida: '{addr}' (usa ej: 192.168.1.177)"))?;
                let s = TcpStream::connect_timeout(&parsed, Duration::from_millis(2200))
                    .with_context(|| {
                        format!("Sin respuesta en {normalized} — verifica que OpenCamo esté abierta en el iPhone")
                    })?;
                let _ = s.set_nodelay(true);
                s.set_read_timeout(Some(Duration::from_secs(6)))?;
                s.set_write_timeout(Some(Duration::from_secs(3)))?;
                (s, format!("LAN · {}", parsed.ip()))
            }
        };

        let raw_stream = stream.try_clone().context("cloning control handle")?;
        let mut writer = stream.try_clone().context("cloning TCP writer")?;
        let mut reader = stream;

        let (cmd_tx, cmd_rx): (Sender<CameraControlCommand>, Receiver<CameraControlCommand>) =
            bounded(32);
        let stop = Arc::new(AtomicBool::new(false));

        {
            let mut st = stats.write();
            st.connected = true;
            st.transport_label = label.clone();
            st.status_message = format!("En vivo ({label})");
        }

        // Writer + lightweight RTT ping (every 4s — minimal traffic)
        let stop_w = Arc::clone(&stop);
        let stats_w = Arc::clone(&stats);
        std::thread::Builder::new()
            .name("opencamo-net-tx".to_string())
            .spawn(move || {
                let mut last_ping = Instant::now();
                while !stop_w.load(Ordering::Relaxed) {
                    match cmd_rx.recv_timeout(Duration::from_millis(150)) {
                        Ok(cmd) => {
                            if write_control(&mut writer, &cmd).is_err() {
                                stop_w.store(true, Ordering::Relaxed);
                                break;
                            }
                        }
                        Err(crossbeam_channel::RecvTimeoutError::Timeout) => {}
                        Err(crossbeam_channel::RecvTimeoutError::Disconnected) => break,
                    }

                    if last_ping.elapsed() >= Duration::from_secs(4) {
                        if write_ping(&mut writer, now_micros()).is_err() {
                            stop_w.store(true, Ordering::Relaxed);
                            break;
                        }
                        last_ping = Instant::now();
                    }
                }
                stats_w.write().connected = false;
            })
            .ok();

        // Reader thread — zero-accumulation delivery into decoder
        let stop_r = Arc::clone(&stop);
        let stats_r = Arc::clone(&stats);
        let tel_r = Arc::clone(&telemetry);
        std::thread::Builder::new()
            .name("opencamo-net-rx".to_string())
            .spawn(move || {
                let mut bytes_window = 0usize;
                let mut frames_window = 0u32;
                let mut window_start = Instant::now();

                while !stop_r.load(Ordering::Relaxed) {
                    match read_message(&mut reader) {
                        Ok(FrameMessage::Video(pkt)) => {
                            bytes_window += pkt.annex_b.len();
                            frames_window += 1;

                            // Push to decoder without building multi-frame lag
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
                        Ok(FrameMessage::Telemetry(mut incoming)) => {
                            // Preserve previously received static lenses list if omitted for bandwidth savings!
                            let mut cur = tel_r.write();
                            if incoming.lenses.is_empty() && !cur.lenses.is_empty() {
                                incoming.lenses = cur.lenses.clone();
                            }
                            *cur = incoming;
                        }
                        Ok(FrameMessage::PingPong(sent_us)) => {
                            let now_us = now_micros();
                            if now_us >= sent_us {
                                stats_r.write().rtt_ms = (now_us - sent_us) as f32 / 1000.0;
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
                                st.status_message = format!("Desconectado: {e}");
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
            raw_stream,
            stop,
            stats,
        })
    }

    pub fn send_command(&self, cmd: CameraControlCommand) {
        let _ = self.cmd_tx.try_send(cmd);
    }

    /// Instantaneous 0ms socket shutdown.
    pub fn disconnect(&self) {
        self.stop.store(true, Ordering::Relaxed);
        let _ = self.raw_stream.shutdown(Shutdown::Both);
        let mut st = self.stats.write();
        st.connected = false;
        st.rx_fps = 0.0;
        st.rx_mbps = 0.0;
        st.status_message = "Desconectado.".to_string();
    }
}

impl Drop for StreamClient {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        let _ = self.raw_stream.shutdown(Shutdown::Both);
    }
}

fn now_micros() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_micros() as u64)
        .unwrap_or(0)
}

/// Accepts bare IPv4 like `192.168.1.177` or `192.168.1.177:54321`.
pub fn normalize_host_port(input: &str, default_port: u16) -> String {
    let trimmed = input.trim();
    if trimmed.contains(':') {
        trimmed.to_string()
    } else {
        format!("{trimmed}:{default_port}")
    }
}

/// 100% Offline Pure-LAN one-shot IP finder (ZERO internet addresses — only RFC1918 private LAN routes).
fn scan_offline_lan_once(port: u16, hint_ip: Option<&str>) -> Option<IpAddr> {
    if let Some(h) = hint_ip {
        if !h.trim().is_empty() {
            let norm = normalize_host_port(h, port);
            if let Ok(sa) = norm.parse::<SocketAddr>() {
                if TcpStream::connect_timeout(&sa, Duration::from_millis(90)).is_ok() {
                    return Some(sa.ip());
                }
            }
        }
    }

    if let Ok(hotspot) = format!("172.20.10.1:{port}").parse::<SocketAddr>() {
        if TcpStream::connect_timeout(&hotspot, Duration::from_millis(60)).is_ok() {
            return Some(hotspot.ip());
        }
    }

    // Strictly local RFC1918 private gateway probes (never touches public internet!)
    let mut prefixes: Vec<[u8; 3]> = Vec::new();
    let mut self_hosts: Vec<[u8; 4]> = Vec::new();
    for private_gw in ["192.168.1.1:80", "192.168.0.1:80", "192.168.100.1:80", "10.0.0.1:80"] {
        if let Ok(probe) = UdpSocket::bind("0.0.0.0:0") {
            if probe.connect(private_gw).is_ok() {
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
                    if TcpStream::connect_timeout(&target, Duration::from_millis(85)).is_ok() {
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
