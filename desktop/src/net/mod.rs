use crate::protocol::{
    read_message, write_control, write_ping, CameraControlCommand, DeviceTelemetry,
    DiscoveryBeacon, FrameMessage, VideoPacket, DEFAULT_DISCOVERY_PORT, DEFAULT_USB_LOOPBACK_PORT,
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
    stop: Arc<AtomicBool>,
}

impl WifiDiscovery {
    pub fn start() -> Self {
        let devices = Arc::new(RwLock::new(HashMap::new()));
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

        Self { devices, stop }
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
                let parsed: SocketAddr = addr
                    .parse()
                    .with_context(|| format!("Dirección IP:puerto inválida: {addr}"))?;
                let s = TcpStream::connect_timeout(&parsed, Duration::from_secs(3))
                    .with_context(|| format!("No se pudo conectar a {addr}"))?;
                let _ = s.set_nodelay(true);
                s.set_read_timeout(Some(Duration::from_secs(5)))?;
                s.set_write_timeout(Some(Duration::from_secs(3)))?;
                (s, format!("Wi-Fi ({addr})"))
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
