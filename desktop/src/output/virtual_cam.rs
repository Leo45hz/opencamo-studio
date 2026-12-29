//! Pure-Rust Windows Virtual Camera sender compatible with the open-source MIT
//! UnityCapture DirectShow filter (`UnityCapture_SharedMemData`).
//!
//! Once UnityCapture's DirectShow filter is installed (`Install.bat`), any Windows app
//! (Discord, Zoom, Google Meet, Microsoft Teams, OBS Studio) sees "Unity Video Capture"
//! as a native webcam fed at up to 4K 60fps directly from OpenCamo Studio!

use anyhow::{bail, Result};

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

#[repr(C)]
struct SharedMemHeader {
    max_size: u32,
    width: i32,
    height: i32,
    stride: i32,
    format: i32,     // 0 = FORMAT_UINT8 (RGBA)
    resizemode: i32, // 1 = RESIZEMODE_LINEAR
    mirrormode: i32, // 0 = disabled
    timeout: i32,    // ms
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
    max_bytes: usize,
    pub active: bool,
    pub frames_sent: u64,
}

// Safety: VirtualCamOutput is owned and driven from a single UI/output owner or guarded by Mutex
unsafe impl Send for VirtualCamOutput {}

#[cfg(windows)]
fn to_wide(s: &str) -> Vec<u16> {
    OsStr::new(s).encode_wide().chain(Some(0)).collect()
}

impl VirtualCamOutput {
    /// Initializes the UnityCapture shared-memory channel (device index 0 = "Unity Video Capture").
    pub fn start(max_width: u32, max_height: u32) -> Result<Self> {
        #[cfg(not(windows))]
        {
            let _ = (max_width, max_height);
            bail!("La Cámara Virtual solo está soportada en Windows.");
        }

        #[cfg(windows)]
        unsafe {
            let max_bytes = (max_width as usize) * (max_height as usize) * 4;
            let total_size = std::mem::size_of::<SharedMemHeader>() + max_bytes;

            let mutex_name = to_wide("UnityCapture_Mutex");
            let want_name = to_wide("UnityCapture_WantFrame");
            let sent_name = to_wide("UnityCapture_SentFrame");
            let mem_name = to_wide("UnityCapture_SharedMemData");

            let mutex = CreateMutexW(ptr::null(), 0, mutex_name.as_ptr());
            if mutex.is_null() {
                bail!("No se pudo crear UnityCapture_Mutex");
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
                bail!("No se pudo crear el bloque de memoria compartida UnityCapture_SharedMemData");
            }

            let view = MapViewOfFile(file_mapping, FILE_MAP_WRITE, 0, 0, total_size);
            if view.Value.is_null() {
                CloseHandle(file_mapping);
                CloseHandle(mutex);
                if !want_event.is_null() {
                    CloseHandle(want_event);
                }
                if !sent_event.is_null() {
                    CloseHandle(sent_event);
                }
                bail!("No se pudo mapear la memoria compartida de la Cámara Virtual");
            }

            Ok(Self {
                mutex,
                want_event,
                sent_event,
                file_mapping,
                mapped_ptr: view.Value as *mut u8,
                max_bytes,
                active: true,
                frames_sent: 0,
            })
        }
    }

    /// Sends an RGBA8 frame to the Windows Virtual Camera if a receiver is ready.
    pub fn push_rgba(&mut self, width: u32, height: u32, rgba: &[u8]) {
        #[cfg(windows)]
        unsafe {
            if !self.active || self.mapped_ptr.is_null() {
                return;
            }
            let frame_len = (width as usize) * (height as usize) * 4;
            if frame_len == 0 || frame_len > self.max_bytes || rgba.len() < frame_len {
                return;
            }

            // Non-blocking check: only copy if a consumer (Discord/Zoom/OBS) wants a frame
            // or if the mutex can be acquired immediately without stalling UI.
            if WaitForSingleObject(self.mutex, 2) != WAIT_OBJECT_0 {
                return;
            }

            let header = self.mapped_ptr as *mut SharedMemHeader;
            (*header).max_size = self.max_bytes as u32;
            (*header).width = width as i32;
            (*header).height = height as i32;
            (*header).stride = (width * 4) as i32;
            (*header).format = 0; // RGBA UINT8
            (*header).resizemode = 1; // Linear resize if consumer asks for different resolution
            (*header).mirrormode = 0;
            (*header).timeout = 1000;

            let data_ptr = self.mapped_ptr.add(std::mem::size_of::<SharedMemHeader>());
            // UnityCapture expects bottom-up rows (OpenGL/Unity convention), so flip rows vertically
            let row_bytes = (width as usize) * 4;
            for y in 0..(height as usize) {
                let src_row = (height as usize - 1 - y) * row_bytes;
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
