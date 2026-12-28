//! What this PC is, for the About page and the error report. Read when asked,
//! never saved and never sent.

use crate::app::App;
use crate::background::update;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Pc {
    pub processor: String,
    pub memory: String,
    pub windows: String,
    pub graphics: String,
    pub mainboard: String,
    pub disk: String,
}

impl Pc {
    pub fn rows(&self) -> [(&'static str, &str); 6] {
        [
            ("Processor", &self.processor),
            ("Memory", &self.memory),
            ("Windows", &self.windows),
            ("Graphics card", &self.graphics),
            ("Mainboard", &self.mainboard),
            ("First disk", &self.disk),
        ]
    }

    pub fn text(&self) -> String {
        let lines = self.rows().map(|(name, value)| format!("{name}: {value}"));
        lines.join("\n")
    }
}

const UNKNOWN: &str = "Unknown";

pub(crate) fn read() -> Pc {
    let known = |value: Option<String>| value.unwrap_or_else(|| UNKNOWN.to_owned());
    Pc {
        processor: known(win::processor()),
        memory: known(win::memory_bytes().map(gigabytes)),
        windows: windows_build(),
        graphics: known(win::graphics()),
        mainboard: known(win::mainboard()),
        disk: known(win::disk()),
    }
}

/// Such as `build 26100.4652`.
pub(crate) fn windows_build() -> String {
    win::build().unwrap_or_else(|| UNKNOWN.to_owned())
}

/// Rounded up: the firmware keeps a little of what is installed.
fn gigabytes(bytes: u64) -> String {
    format!("{} GB", bytes.div_ceil(1 << 30))
}

impl App {
    pub(crate) fn load_pc(&mut self) {
        self.background.read(async {
            let pc = tokio::task::spawn_blocking(read).await;
            update(move |app| app.services.page.pc = pc.ok())
        });
    }
}

mod win {
    #![allow(unsafe_code)]

    use std::ptr::null_mut;

    use windows_sys::Win32::Graphics::Gdi::{DISPLAY_DEVICEW, EnumDisplayDevicesW};
    use windows_sys::Win32::System::Registry::{
        HKEY_LOCAL_MACHINE, REG_DWORD, RRF_RT_REG_DWORD, RRF_RT_REG_SZ, RegGetValueW,
    };
    use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};

    const WINDOWS: &str = r"SOFTWARE\Microsoft\Windows NT\CurrentVersion";
    const PROCESSOR: &str = r"HARDWARE\DESCRIPTION\System\CentralProcessor\0";
    const PRIMARY_DEVICE: u32 = 4;

    fn wide(text: &str) -> Vec<u16> {
        text.encode_utf16().chain([0]).collect()
    }

    fn until_nul(text: &[u16]) -> Option<String> {
        let end = text.iter().position(|&c| c == 0).unwrap_or(text.len());
        let text = String::from_utf16_lossy(&text[..end]).trim().to_owned();
        (!text.is_empty()).then_some(text)
    }

    fn text(key: &str, name: &str) -> Option<String> {
        let (key, name) = (wide(key), wide(name));
        let mut value = [0u16; 256];
        let mut size = size_of_val(&value) as u32;
        // SAFETY: the names end in NUL and `size` is the size of `value`.
        let error = unsafe {
            RegGetValueW(
                HKEY_LOCAL_MACHINE,
                key.as_ptr(),
                name.as_ptr(),
                RRF_RT_REG_SZ,
                null_mut(),
                value.as_mut_ptr().cast(),
                &mut size,
            )
        };
        if error != 0 {
            return None;
        }
        until_nul(&value)
    }

    fn number(key: &str, name: &str) -> Option<u32> {
        let (key, name) = (wide(key), wide(name));
        let (mut value, mut kind, mut size) = (0u32, REG_DWORD, 4u32);
        // SAFETY: the names end in NUL and `value` holds the 4 bytes of `size`.
        let error = unsafe {
            RegGetValueW(
                HKEY_LOCAL_MACHINE,
                key.as_ptr(),
                name.as_ptr(),
                RRF_RT_REG_DWORD,
                &mut kind,
                std::ptr::from_mut(&mut value).cast(),
                &mut size,
            )
        };
        (error == 0).then_some(value)
    }

    pub(super) fn processor() -> Option<String> {
        text(PROCESSOR, "ProcessorNameString")
    }

    pub(super) fn build() -> Option<String> {
        let build = text(WINDOWS, "CurrentBuildNumber")?;
        Some(match number(WINDOWS, "UBR") {
            Some(revision) => format!("build {build}.{revision}"),
            None => format!("build {build}"),
        })
    }

    pub(super) fn memory_bytes() -> Option<u64> {
        let mut status = MEMORYSTATUSEX {
            dwLength: size_of::<MEMORYSTATUSEX>() as u32,
            ..Default::default()
        };
        // SAFETY: `status` states its own size.
        (unsafe { GlobalMemoryStatusEx(&mut status) } != 0).then_some(status.ullTotalPhys)
    }

    /// Maker and model, as the firmware names them. No serial number.
    pub(super) fn mainboard() -> Option<String> {
        const BIOS: &str = r"HARDWARE\DESCRIPTION\System\BIOS";
        let maker = text(BIOS, "BaseBoardManufacturer");
        let model = text(BIOS, "BaseBoardProduct");
        let both: Vec<_> = [maker, model].into_iter().flatten().collect();
        (!both.is_empty()).then(|| both.join(" "))
    }

    /// The model of disk 0.
    pub(super) fn disk() -> Option<String> {
        let device = text(r"SYSTEM\CurrentControlSet\Services\disk\Enum", "0")?;
        let key = format!(r"SYSTEM\CurrentControlSet\Enum\{device}");
        text(&key, "FriendlyName")
    }

    /// The adapter of the primary monitor.
    pub(super) fn graphics() -> Option<String> {
        for index in 0..16 {
            // SAFETY: a plain C structure for which all zeroes is valid.
            let mut device: DISPLAY_DEVICEW = unsafe { std::mem::zeroed() };
            device.cb = size_of::<DISPLAY_DEVICEW>() as u32;
            // SAFETY: `device` states its own size; no device name is passed.
            if unsafe { EnumDisplayDevicesW(std::ptr::null(), index, &mut device, 0) } == 0 {
                break;
            }
            if device.StateFlags & PRIMARY_DEVICE != 0 {
                return until_nul(&device.DeviceString);
            }
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn this_pc_can_be_read() {
        let pc = read();
        assert!(pc.windows.starts_with("build "), "{pc:?}");
        assert!(pc.memory.ends_with(" GB"), "{pc:?}");
        assert_ne!(pc.processor, UNKNOWN);
        assert_eq!(gigabytes(17_054_000_000), "16 GB");
    }
}
