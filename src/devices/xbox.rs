//! Xbox controllers (and compatible ones) through XInput. Windows only gives four steps here,
//! so they are shown as words, not as a made-up percentage.

use super::{Charge, Device, Kind, Scan};
use windows_sys::core::{s, w};
use windows_sys::Win32::Foundation::{FreeLibrary, HMODULE};
use windows_sys::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryExW, LOAD_LIBRARY_SEARCH_SYSTEM32};
use windows_sys::Win32::UI::Input::XboxController::*;

type GetBattery = unsafe extern "system" fn(u32, BATTERY_DEVTYPE, *mut XINPUT_BATTERY_INFORMATION) -> u32;

/// Windows' XInput, only in memory while a controller is there.
pub struct XInput {
    lib: HMODULE,
    battery: GetBattery,
}

impl XInput {
    pub fn load() -> Option<XInput> {
        unsafe {
            let lib = LoadLibraryExW(w!("xinput1_4.dll"), std::ptr::null_mut(), LOAD_LIBRARY_SEARCH_SYSTEM32);
            if lib.is_null() {
                return None;
            }
            let Some(f) = GetProcAddress(lib, s!("XInputGetBatteryInformation")) else {
                FreeLibrary(lib);
                return None;
            };
            Some(XInput { lib, battery: std::mem::transmute::<unsafe extern "system" fn() -> isize, GetBattery>(f) })
        }
    }

    pub fn scan(&self, out: &mut Scan) {
        for pad in 0..4u32 {
            let mut b: XINPUT_BATTERY_INFORMATION = unsafe { std::mem::zeroed() };
            if unsafe { (self.battery)(pad, BATTERY_DEVTYPE_GAMEPAD, &mut b) } != 0 {
                continue;
            }
            // 2 = alkaline, 3 = rechargeable. Others are wired, virtual or unknown.
            if !matches!(b.BatteryType, 2 | 3) || b.BatteryLevel > 3 {
                continue;
            }
            out.found.push(Device {
                id: format!("xbox:{pad}"), name: "Xbox controller".into(), kind: Kind::Controller,
                charge: Charge::Step(b.BatteryLevel), charging: false, asleep: None,
            });
        }
    }
}

impl Drop for XInput {
    fn drop(&mut self) {
        unsafe { FreeLibrary(self.lib) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loads_and_answers() {
        XInput::load().expect("xinput1_4.dll").scan(&mut Scan::default());
    }
}
