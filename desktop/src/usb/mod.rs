use anyhow::{anyhow, bail, Context, Result};
use parking_lot::RwLock;
use plist::{Dictionary, Value};
use std::io::{Cursor, Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

const USBMUXD_ADDR: &str = "127.0.0.1:27015";
const USBMUXD_VERSION_PLIST: u32 = 1;
const USBMUXD_MSG_PLIST: u32 = 8;

#[derive(Debug, Clone)]
pub struct UsbDevice {
    pub device_id: i64,
    pub serial_number: String,
    pub product_id: i64,
    pub connection_type: String,
}

#[derive(Debug, Clone, Default)]
pub struct UsbState {
    pub service_available: bool,
    pub devices: Vec<UsbDevice>,
    pub last_error: Option<String>,
}

fn send_plist_packet(stream: &mut TcpStream, tag: u32, dict: &Dictionary) -> Result<()> {
    let mut xml_buf = Vec::new();
    Value::Dictionary(dict.clone())
        .to_writer_xml(&mut xml_buf)
        .context("serializing usbmuxd plist")?;

    let total_len = (16 + xml_buf.len()) as u32;
    let mut header = [0u8; 16];
    header[0..4].copy_from_slice(&total_len.to_le_bytes());
    header[4..8].copy_from_slice(&USBMUXD_VERSION_PLIST.to_le_bytes());
    header[8..12].copy_from_slice(&USBMUXD_MSG_PLIST.to_le_bytes());
    header[12..16].copy_from_slice(&tag.to_le_bytes());

    stream.write_all(&header)?;
    stream.write_all(&xml_buf)?;
    stream.flush()?;
    Ok(())
}

fn recv_plist_packet(stream: &mut TcpStream) -> Result<(u32, Dictionary)> {
    let mut header = [0u8; 16];
    stream
        .read_exact(&mut header)
        .context("reading usbmuxd header")?;

    let total_len = u32::from_le_bytes(header[0..4].try_into().unwrap()) as usize;
    let tag = u32::from_le_bytes(header[12..16].try_into().unwrap());
    if total_len < 16 || total_len > 4 * 1024 * 1024 {
        bail!("Invalid usbmuxd packet length: {total_len}");
    }

    let body_len = total_len - 16;
    let mut body = vec![0u8; body_len];
    stream
        .read_exact(&mut body)
        .context("reading usbmuxd plist body")?;

    let value = Value::from_reader(Cursor::new(body)).context("parsing usbmuxd plist response")?;
    let dict = value
        .into_dictionary()
        .ok_or_else(|| anyhow!("usbmuxd response was not a dictionary"))?;
    Ok((tag, dict))
}

fn base_request(message_type: &str) -> Dictionary {
    let mut dict = Dictionary::new();
    dict.insert(
        "MessageType".to_string(),
        Value::String(message_type.to_string()),
    );
    dict.insert(
        "ClientVersionString".to_string(),
        Value::String("OpenCamo-Studio-0.1".to_string()),
    );
    dict.insert(
        "ProgName".to_string(),
        Value::String("OpenCamo".to_string()),
    );
    dict
}

/// Lists all iOS devices currently attached over USB via Apple Mobile Device Service (usbmuxd).
pub fn list_usb_devices() -> Result<Vec<UsbDevice>> {
    let addr: SocketAddr = USBMUXD_ADDR.parse().unwrap();
    let mut stream = TcpStream::connect_timeout(&addr, Duration::from_millis(1500))
        .context("Apple Mobile Device Service (usbmuxd) no disponible en 127.0.0.1:27015")?;
    stream.set_read_timeout(Some(Duration::from_secs(2)))?;
    stream.set_write_timeout(Some(Duration::from_secs(2)))?;

    let req = base_request("ListDevices");
    send_plist_packet(&mut stream, 1, &req)?;
    let (_tag, resp) = recv_plist_packet(&mut stream)?;

    let mut devices = Vec::new();
    if let Some(list) = resp.get("DeviceList").and_then(|v| v.as_array()) {
        for item in list {
            let Some(entry) = item.as_dictionary() else {
                continue;
            };
            let device_id = entry
                .get("DeviceID")
                .and_then(|v| v.as_signed_integer())
                .unwrap_or(0);
            let props = entry.get("Properties").and_then(|v| v.as_dictionary());
            let serial_number = props
                .and_then(|p| p.get("SerialNumber"))
                .and_then(|v| v.as_string())
                .unwrap_or("Unknown")
                .to_string();
            let product_id = props
                .and_then(|p| p.get("ProductID"))
                .and_then(|v| v.as_signed_integer())
                .unwrap_or(0);
            let connection_type = props
                .and_then(|p| p.get("ConnectionType"))
                .and_then(|v| v.as_string())
                .unwrap_or("USB")
                .to_string();

            if connection_type.eq_ignore_ascii_case("USB") {
                devices.push(UsbDevice {
                    device_id,
                    serial_number,
                    product_id,
                    connection_type,
                });
            }
        }
    }
    Ok(devices)
}

/// Opens a direct high-speed USB TCP tunnel to `remote_port` on the specified iOS `device_id`.
pub fn connect_usb_port(device_id: i64, remote_port: u16) -> Result<TcpStream> {
    let addr: SocketAddr = USBMUXD_ADDR.parse().unwrap();
    let mut stream = TcpStream::connect_timeout(&addr, Duration::from_secs(2))
        .context("No se pudo conectar con Apple usbmuxd (127.0.0.1:27015)")?;
    stream.set_read_timeout(Some(Duration::from_secs(3)))?;
    stream.set_write_timeout(Some(Duration::from_secs(3)))?;
    let _ = stream.set_nodelay(true);

    // Apple usbmuxd requires PortNumber in network byte order (big-endian) stored as integer!
    let port_network_order = remote_port.to_be() as u64;

    let mut req = base_request("Connect");
    req.insert("DeviceID".to_string(), Value::Integer(device_id.into()));
    req.insert(
        "PortNumber".to_string(),
        Value::Integer(port_network_order.into()),
    );

    send_plist_packet(&mut stream, 2, &req)?;
    let (_tag, resp) = recv_plist_packet(&mut stream)?;

    let number = resp
        .get("Number")
        .and_then(|v| v.as_signed_integer())
        .unwrap_or(-1);

    match number {
        0 => {
            // Connection upgraded to raw TCP stream directly to iPhone!
            stream.set_read_timeout(Some(Duration::from_secs(5)))?;
            stream.set_write_timeout(Some(Duration::from_secs(3)))?;
            Ok(stream)
        }
        2 => bail!("El dispositivo USB (ID {device_id}) no está conectado"),
        3 => bail!("Puerto {remote_port} cerrado en el iPhone. Abre la app OpenCamo en tu iPhone primero."),
        other => bail!("Error de usbmuxd al conectar (código {other})"),
    }
}

pub struct UsbMonitor {
    pub state: Arc<RwLock<UsbState>>,
    stop: Arc<AtomicBool>,
}

impl UsbMonitor {
    pub fn start() -> Self {
        let state = Arc::new(RwLock::new(UsbState::default()));
        let stop = Arc::new(AtomicBool::new(false));

        let state_bg = Arc::clone(&state);
        let stop_bg = Arc::clone(&stop);

        std::thread::Builder::new()
            .name("opencamo-usb-monitor".to_string())
            .spawn(move || {
                let mut consecutive_failures = 0u32;
                while !stop_bg.load(Ordering::Relaxed) {
                    match list_usb_devices() {
                        Ok(devs) => {
                            consecutive_failures = 0;
                            let mut s = state_bg.write();
                            s.service_available = true;
                            s.devices = devs;
                            s.last_error = None;
                        }
                        Err(e) => {
                            consecutive_failures += 1;
                            if consecutive_failures >= 3 {
                                let mut s = state_bg.write();
                                s.service_available = false;
                                s.devices.clear();
                                s.last_error = Some(e.to_string());
                            }
                        }
                    }
                    for _ in 0..15 {
                        if stop_bg.load(Ordering::Relaxed) {
                            break;
                        }
                        std::thread::sleep(Duration::from_millis(100));
                    }
                }
            })
            .ok();

        Self { state, stop }
    }
}

impl Drop for UsbMonitor {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}
