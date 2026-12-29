//! Native Windows DirectShow Virtual Webcam output ("OpenCamo Studio") powered by
//! the MIT-licensed UnityCapture DirectShow filter (`UnityCaptureFilter64.dll`).
//!
//! Matches `Source/shared.inl` from `schellingb/UnityCapture` byte-for-byte:
//! - Mutex:  `UnityCapture_Mutx`
//! - Want:   `UnityCapture_Want`
//! - Sent:   `UnityCapture_Sent`
//! - Memory: `UnityCapture_Data` (`sizeof(SharedMemHeader) + MAX_SHARED_IMAGE_SIZE`)
//! - Stride: `width` (in pixels, NOT bytes!)
//! - Rows:   Bottom-up RGBA8 for DirectShow DIB orientation.

use anyhow::{bail, Context, Result};
use std::path::{Path, PathBuf};
use std::process::Command;

#[cfg(windows)]
use std::ffi::OsStr;
#[cfg(windows)]
use std::os::windows::ffi::OsStrExt;
#[cfg(windows)]
use std::ptr;
#[cfg(windows)]
use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, INVALID_HANDLE_VALUE, WAIT_OBJECT_0};
#[cfg(windows)]
use windows_sys::Win32::System::Memory::{
    CreateFileMappingW, MapViewOfFile, UnmapViewOfFile, FILE_MAP_WRITE,
    MEMORY_MAPPED_VIEW_ADDRESS, PAGE_READWRITE,
};
#[cfg(windows)]
use windows_sys::Win32::System::Threading::{
    CreateEventW, CreateMutexW, ReleaseMutex, SetEvent, WaitForSingleObject,
};

/// Exact constant from `UnityCapture/Source/shared.inl`: `3840 * 2160 * 4 * sizeof(short)`
const MAX_SHARED_IMAGE_SIZE: usize = 3840 * 2160 * 4 * 2; // 66,355,200 bytes

#[repr(C)]
struct SharedMemHeader {
    max_size: u32,
    width: i32,
    height: i32,
    stride: i32,     // IN PIXELS (`width`), per UnityCaptureFilter.cpp line 585!
    format: i32,     // 0 = FORMAT_UINT8 (RGBA8)
    resizemode: i32, // 1 = RESIZEMODE_LINEAR
    mirrormode: i32, // 0 = MIRRORMODE_DISABLED
    timeout: i32,    // ms before showing "sending stopped"
}

pub struct VirtualCamOutput {
    #[cfg(windows)]
    mutex: HANDLE,
    #[cfg(windows)]
    want_event: HANDLE,
    #[cfg(windows)]
    sent_event: HANDLE,
    #[cfg(windows)]
    file_mapping: HANDLE,
    #[cfg(windows)]
    mapped_ptr: *mut u8,
    pub active: bool,
    pub frames_sent: u64,
}

unsafe impl Send for VirtualCamOutput {}

#[cfg(windows)]
fn to_wide(s: &str) -> Vec<u16> {
    OsStr::new(s).encode_wide().chain(Some(0)).collect()
}

impl VirtualCamOutput {
    /// Opens or creates the shared memory channel for CapNum 0 ("OpenCamo Studio").
    /// Can be started BEFORE or AFTER OBS / Discord / Zoom opens the webcam!
    pub fn start() -> Result<Self> {
        #[cfg(not(windows))]
        {
            bail!("La Cámara Virtual solo está soportada en Windows.");
        }

        #[cfg(windows)]
        unsafe {
            let total_size = std::mem::size_of::<SharedMemHeader>() + MAX_SHARED_IMAGE_SIZE;

            // Exact CapNum=0 kernel object names from UnityCapture/Source/shared.inl!
            let mutex_name = to_wide("UnityCapture_Mutx");
            let want_name = to_wide("UnityCapture_Want");
            let sent_name = to_wide("UnityCapture_Sent");
            let mem_name = to_wide("UnityCapture_Data");

            let mutex = CreateMutexW(ptr::null(), 0, mutex_name.as_ptr());
            if mutex.is_null() {
                bail!("No se pudo abrir UnityCapture_Mutx");
            }
            let want_event = CreateEventW(ptr::null(), 0, 0, want_name.as_ptr());
            let sent_event = CreateEventW(ptr::null(), 0, 0, sent_name.as_ptr());

            let file_mapping = CreateFileMappingW(
                INVALID_HANDLE_VALUE,
                ptr::null(),
                PAGE_READWRITE,
                ((total_size as u64) >> 32) as u32,
                (total_size & 0xFFFF_FFFF) as u32,
                mem_name.as_ptr(),
            );
            if file_mapping.is_null() {
                CloseHandle(mutex);
                if !want_event.is_null() {
                    CloseHandle(want_event);
                }
                if !sent_event.is_null() {
                    CloseHandle(sent_event);
                }
                bail!("No se pudo crear el canal de memoria UnityCapture_Data");
            }

            let view = MapViewOfFile(file_mapping, FILE_MAP_WRITE, 0, 0, 0);
            if view.Value.is_null() {
                CloseHandle(file_mapping);
                CloseHandle(mutex);
                if !want_event.is_null() {
                    CloseHandle(want_event);
                }
                if !sent_event.is_null() {
                    CloseHandle(sent_event);
                }
                bail!("No se pudo mapear la memoria de la Cámara Virtual");
            }

            let mapped_ptr = view.Value as *mut u8;
            // Initialize maxSize if we created the mapping first
            if WaitForSingleObject(mutex, 50) == WAIT_OBJECT_0 {
                let header = mapped_ptr as *mut SharedMemHeader;
                if (*header).max_size == 0 {
                    (*header).max_size = MAX_SHARED_IMAGE_SIZE as u32;
                }
                ReleaseMutex(mutex);
            }

            Ok(Self {
                mutex,
                want_event,
                sent_event,
                file_mapping,
                mapped_ptr,
                active: true,
                frames_sent: 0,
            })
        }
    }

    /// Pushes an RGBA8 frame to the "OpenCamo Studio" Windows webcam.
    pub fn push_rgba(&mut self, width: u32, height: u32, rgba: &[u8]) {
        #[cfg(windows)]
        unsafe {
            if !self.active || self.mapped_ptr.is_null() {
                return;
            }
            let frame_len = (width as usize) * (height as usize) * 4;
            if frame_len == 0 || frame_len > MAX_SHARED_IMAGE_SIZE || rgba.len() < frame_len {
                return;
            }

            if WaitForSingleObject(self.mutex, 5) != WAIT_OBJECT_0 {
                return;
            }

            let header = self.mapped_ptr as *mut SharedMemHeader;
            (*header).max_size = MAX_SHARED_IMAGE_SIZE as u32;
            (*header).width = width as i32;
            (*header).height = height as i32;
            (*header).stride = width as i32; // Stride in PIXELS!
            (*header).format = 0; // FORMAT_UINT8 (RGBA8)
            (*header).resizemode = 1; // RESIZEMODE_LINEAR (scales cleanly if Discord/Zoom asks for 720p/1080p!)
            (*header).mirrormode = 0;
            (*header).timeout = 2000;

            let data_ptr = self.mapped_ptr.add(std::mem::size_of::<SharedMemHeader>());
            // Flip vertically because DirectShow DIBs are bottom-up
            let row_bytes = (width as usize) * 4;
            let h = height as usize;
            for y in 0..h {
                let src_row = (h - 1 - y) * row_bytes;
                let dst_row = y * row_bytes;
                ptr::copy_nonoverlapping(
                    rgba.as_ptr().add(src_row),
                    data_ptr.add(dst_row),
                    row_bytes,
                );
            }

            ReleaseMutex(self.mutex);
            if !self.sent_event.is_null() {
                SetEvent(self.sent_event);
            }
            self.frames_sent += 1;
        }
    }
}

impl Drop for VirtualCamOutput {
    fn drop(&mut self) {
        #[cfg(windows)]
        unsafe {
            if !self.mapped_ptr.is_null() {
                UnmapViewOfFile(MEMORY_MAPPED_VIEW_ADDRESS {
                    Value: self.mapped_ptr as *mut _,
                });
                self.mapped_ptr = ptr::null_mut();
            }
            if !self.file_mapping.is_null() {
                CloseHandle(self.file_mapping);
            }
            if !self.want_event.is_null() {
                CloseHandle(self.want_event);
            }
            if !self.sent_event.is_null() {
                CloseHandle(self.sent_event);
            }
            if !self.mutex.is_null() {
                CloseHandle(self.mutex);
            }
        }
    }
}

/// Locates `driver/UnityCaptureFilter64.dll` next to the executable or workspace.
pub fn find_driver_dir() -> Option<PathBuf> {
    let mut candidates = Vec::new();
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            candidates.push(dir.join("driver"));
            // When running from target/release/, also check ../../driver
            if let Some(grand) = dir.parent().and_then(|p| p.parent()) {
                candidates.push(grand.join("driver"));
            }
        }
    }
    candidates.push(PathBuf::from("driver"));
    candidates.push(PathBuf::from("desktop/driver"));

    candidates
        .into_iter()
        .find(|d| d.join("UnityCaptureFilter64.dll").exists())
}

/// Checks Windows Registry to see if the UnityCapture DirectShow filter CLSID is already installed.
pub fn is_virtual_cam_driver_installed() -> bool {
    #[cfg(not(windows))]
    {
        return false;
    }
    #[cfg(windows)]
    {
        // UnityCapture CLSID_UnityVideoCapture = {5C2CD55C-92AD-4999-8666-912BD3E70001} (or check reg query)
        use std::os::windows::process::CommandExt;
        let out = Command::new("reg")
            .args([
                "query",
                "HKCR\\CLSID\\{860BB310-5D01-11d0-BD3B-00A0C911CE86}\\Instance",
                "/s",
            ])
            .creation_flags(0x0800_0000)
            .output();
        if let Ok(o) = out {
            let txt = String::from_utf8_lossy(&o.stdout);
            return txt.contains("OpenCamo") || txt.contains("Unity Video Capture");
        }
        false
    }
}

/// Registers `UnityCaptureFilter64.dll` + `UnityCaptureFilter32.dll` via Windows UAC (`RunAs`)
/// with the custom webcam name `"OpenCamo Studio"`, so it appears as `"OpenCamo Studio"` in
/// OBS Studio, Discord, Zoom, Meet, Chrome, and Teams!
pub fn install_opencamo_webcam_driver() -> Result<()> {
    let dir = find_driver_dir().context(
        "No se encontró la carpeta `driver/UnityCaptureFilter64.dll` junto a OpenCamo Studio",
    )?;
    let dll64 = dir.join("UnityCaptureFilter64.dll");
    let dll32 = dir.join("UnityCaptureFilter32.dll");

    run_regsvr_elevated(&dll64, &dll32, false)
}

pub fn uninstall_opencamo_webcam_driver() -> Result<()> {
    let dir = find_driver_dir().context("No se encontró la carpeta `driver/`")?;
    let dll64 = dir.join("UnityCaptureFilter64.dll");
    let dll32 = dir.join("UnityCaptureFilter32.dll");

    run_regsvr_elevated(&dll64, &dll32, true)
}

fn run_regsvr_elevated(dll64: &Path, dll32: &Path, uninstall: bool) -> Result<()> {
    let d64 = dll64.to_string_lossy();
    let d32 = dll32.to_string_lossy();

    let cmd_args = if uninstall {
        format!(
            "/c regsvr32 /s /u \"{d64}\" & regsvr32 /s /u \"{d32}\""
        )
    } else {
        format!(
            "/c regsvr32 /s \"{d64}\" \"/i:UnityCaptureName=OpenCamo Studio\" & regsvr32 /s \"{d32}\" \"/i:UnityCaptureName=OpenCamo Studio\""
        )
    };

    let ps_script = format!(
        "Start-Process -FilePath 'cmd.exe' -ArgumentList '{}' -Verb RunAs -Wait",
        cmd_args.replace('\'', "''")
    );

    let status = Command::new("powershell")
        .args(["-NoProfile", "-WindowStyle", "Hidden", "-Command", &ps_script])
        .status()
        .context("No se pudo solicitar permisos de Administrador (UAC)")?;

    if !status.success() {
        bail!("La instalación del driver fue cancelada o falló");
    }
    Ok(())
}
