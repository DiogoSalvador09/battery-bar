//! Lists HID devices and talks to them with timeouts, straight through hid.dll.

use std::time::{Duration, Instant};
use windows_sys::Win32::Devices::DeviceAndDriverInstallation::*;
use windows_sys::Win32::Devices::HumanInterfaceDevice::*;
use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::Storage::FileSystem::*;
use windows_sys::Win32::System::Threading::{CreateEventW, WaitForSingleObject};
use windows_sys::Win32::System::IO::*;

/// One HID collection of a connected device.
#[derive(Clone, Debug, Default)]
pub struct HidInfo {
    pub path: String,
    pub vid: u16,
    pub pid: u16,
    /// USB interface number, when the device has several.
    pub interface: Option<u8>,
    pub page: u16,
    pub usage: u16,
    pub input_len: usize,
    pub output_len: usize,
    pub feature_len: usize,
}

impl HidInfo {
    pub fn is_bluetooth(&self) -> bool {
        self.path.contains("vid&")
    }

    pub fn is_vendor_page(&self) -> bool {
        self.page >= 0xFF00
    }
}

fn hex_after(s: &str, key: &str, len: usize) -> Option<u32> {
    let i = s.find(key)? + key.len();
    u32::from_str_radix(s.get(i..i + len)?, 16).ok()
}

/// (vid, pid, interface) from a device path. USB paths say `vid_046d&pid_c54d&mi_02`;
/// Bluetooth ones say `vid&0002054c_pid&0ce6` (4 digits of id source, then the id).
pub fn parse_path(path: &str) -> Option<(u16, u16, Option<u8>)> {
    let p = path.to_ascii_lowercase();
    if let Some(vid) = hex_after(&p, "vid_", 4) {
        let mi = hex_after(&p, "mi_", 2).map(|v| v as u8);
        return Some((vid as u16, hex_after(&p, "pid_", 4)? as u16, mi));
    }
    let i = p.find("vid&")? + 4;
    let digits: String = p[i..].chars().take_while(|c| c.is_ascii_hexdigit()).collect();
    let vid = u16::from_str_radix(digits.get(digits.len().checked_sub(4)?..)?, 16).ok()?;
    Some((vid, hex_after(&p, "pid&", 4)? as u16, None))
}

/// Every connected HID collection made by one of these vendors. Other devices are never opened.
pub fn list(vendors: &[u16]) -> Vec<HidInfo> {
    let mut out = Vec::new();
    unsafe {
        let mut guid = std::mem::zeroed();
        HidD_GetHidGuid(&mut guid);
        let set = SetupDiGetClassDevsW(&guid, std::ptr::null(), std::ptr::null_mut(), DIGCF_PRESENT | DIGCF_DEVICEINTERFACE);
        if set as isize == -1 {
            return out;
        }
        for i in 0.. {
            let mut data: SP_DEVICE_INTERFACE_DATA = std::mem::zeroed();
            data.cbSize = std::mem::size_of::<SP_DEVICE_INTERFACE_DATA>() as u32;
            if SetupDiEnumDeviceInterfaces(set, std::ptr::null(), &guid, i, &mut data) == 0 {
                break;
            }
            let mut buf = vec![0u64; 256];
            let detail = buf.as_mut_ptr() as *mut SP_DEVICE_INTERFACE_DETAIL_DATA_W;
            (*detail).cbSize = std::mem::size_of::<SP_DEVICE_INTERFACE_DETAIL_DATA_W>() as u32;
            if SetupDiGetDeviceInterfaceDetailW(set, &data, detail, 2048, std::ptr::null_mut(), std::ptr::null_mut()) == 0 {
                continue;
            }
            let p = std::ptr::addr_of!((*detail).DevicePath) as *const u16;
            let len = (0..1020).take_while(|&n| *p.add(n) != 0).count();
            let path = String::from_utf16_lossy(std::slice::from_raw_parts(p, len));
            let Some((vid, pid, interface)) = parse_path(&path) else { continue };
            if !vendors.contains(&vid) {
                continue;
            }
            // Access 0: only asks what the device is, works even when another app owns it.
            let h = CreateFileW(p, 0, FILE_SHARE_READ | FILE_SHARE_WRITE, std::ptr::null(), OPEN_EXISTING, 0, std::ptr::null_mut());
            if h == INVALID_HANDLE_VALUE {
                continue;
            }
            let mut info = HidInfo { path, vid, pid, interface, ..Default::default() };
            let mut pp = std::mem::zeroed();
            if HidD_GetPreparsedData(h, &mut pp) != 0 {
                let mut caps: HIDP_CAPS = std::mem::zeroed();
                if HidP_GetCaps(pp, &mut caps) == HIDP_STATUS_SUCCESS {
                    info.page = caps.UsagePage;
                    info.usage = caps.Usage;
                    info.input_len = caps.InputReportByteLength as usize;
                    info.output_len = caps.OutputReportByteLength as usize;
                    info.feature_len = caps.FeatureReportByteLength as usize;
                }
                HidD_FreePreparsedData(pp);
            }
            CloseHandle(h);
            out.push(info);
        }
        SetupDiDestroyDeviceInfoList(set);
    }
    out
}

/// An open HID collection.
pub struct Port {
    h: HANDLE,
    event: HANDLE,
    input_len: usize,
    output_len: usize,
    feature_len: usize,
}

impl Port {
    fn open_with(info: &HidInfo, access: u32) -> Option<Port> {
        let path: Vec<u16> = info.path.encode_utf16().chain(std::iter::once(0)).collect();
        unsafe {
            let h = CreateFileW(
                path.as_ptr(), access, FILE_SHARE_READ | FILE_SHARE_WRITE, std::ptr::null(),
                OPEN_EXISTING, FILE_FLAG_OVERLAPPED, std::ptr::null_mut(),
            );
            if h == INVALID_HANDLE_VALUE {
                return None;
            }
            let event = CreateEventW(std::ptr::null(), 1, 0, std::ptr::null());
            if event.is_null() {
                CloseHandle(h);
                return None;
            }
            Some(Port { h, event, input_len: info.input_len, output_len: info.output_len, feature_len: info.feature_len })
        }
    }

    pub fn open(info: &HidInfo) -> Option<Port> {
        Port::open_with(info, GENERIC_READ | GENERIC_WRITE)
    }

    /// For feature reports only. Windows keeps mice and keyboards to itself, but still allows this.
    pub fn open_features(info: &HidInfo) -> Option<Port> {
        Port::open_with(info, 0)
    }

    /// Starts a read or write and waits up to `ms`; cancels it cleanly when nothing comes.
    fn transfer(&self, buf: &mut [u8], write: bool, ms: u32) -> Option<usize> {
        unsafe {
            let mut o: OVERLAPPED = std::mem::zeroed();
            o.hEvent = self.event;
            let ok = if write {
                WriteFile(self.h, buf.as_ptr(), buf.len() as u32, std::ptr::null_mut(), &mut o)
            } else {
                ReadFile(self.h, buf.as_mut_ptr(), buf.len() as u32, std::ptr::null_mut(), &mut o)
            };
            let mut n = 0u32;
            if ok == 0 {
                if GetLastError() != ERROR_IO_PENDING {
                    return None;
                }
                if WaitForSingleObject(self.event, ms) != WAIT_OBJECT_0 {
                    CancelIoEx(self.h, &o);
                }
            }
            // Always wait for the end here: `buf` and `o` must outlive the request. If the
            // answer arrived just as it was cancelled, this still returns it.
            (GetOverlappedResult(self.h, &o, &mut n, 1) != 0).then_some(n as usize)
        }
    }

    /// Sends an output report; `data[0]` is the report id. Padded to the size the device wants.
    pub fn write(&self, data: &[u8]) -> bool {
        let mut buf = data.to_vec();
        buf.resize(self.output_len.max(data.len()), 0);
        self.transfer(&mut buf, true, 500).is_some()
    }

    /// The next input report, report id first.
    pub fn read(&self, ms: u32) -> Option<Vec<u8>> {
        let mut buf = vec![0u8; self.input_len.max(1)];
        let n = self.transfer(&mut buf, false, ms)?;
        buf.truncate(n);
        Some(buf)
    }

    /// Reads reports until `pick` accepts one or `ms` has passed.
    pub fn wait_for<T>(&self, ms: u64, mut pick: impl FnMut(&[u8]) -> Option<T>) -> Option<T> {
        let end = Instant::now() + Duration::from_millis(ms);
        loop {
            let left = end.saturating_duration_since(Instant::now()).as_millis() as u32;
            if left == 0 {
                return None;
            }
            if let Some(v) = pick(&self.read(left)?) {
                return Some(v);
            }
        }
    }

    pub fn get_feature(&self, id: u8) -> Option<Vec<u8>> {
        let mut buf = vec![0u8; self.feature_len.max(1)];
        buf[0] = id;
        (unsafe { HidD_GetFeature(self.h, buf.as_mut_ptr() as *mut _, buf.len() as u32) } != 0).then_some(buf)
    }

    pub fn set_feature(&self, data: &[u8]) -> bool {
        unsafe { HidD_SetFeature(self.h, data.as_ptr() as *const _, data.len() as u32) != 0 }
    }
}

impl Drop for Port {
    fn drop(&mut self) {
        unsafe {
            CloseHandle(self.h);
            CloseHandle(self.event);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_usb_and_bluetooth_paths() {
        assert_eq!(parse_path(r"\\?\hid#vid_046d&pid_c54d&mi_02&col02#8&25ef3940&0&0001#{x}"), Some((0x046d, 0xc54d, Some(2))));
        assert_eq!(parse_path(r"\\?\hid#{00001124-0000-1000-8000-00805f9b34fb}_vid&0002054c_pid&0ce6#8&1&0&0000#{x}"), Some((0x054c, 0x0ce6, None)));
        assert_eq!(parse_path(r"\\?\hid#{00001812-0000-1000-8000-00805f9b34fb}&dev&vid_046d&pid_b034&rev_0011#9&1#{x}"), Some((0x046d, 0xb034, None)));
        assert_eq!(parse_path(r"\\?\hid#converteddevice&col01#5&1#{x}"), None);
    }
}
