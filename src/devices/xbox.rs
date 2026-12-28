//! Xbox controllers (and compatible ones) through XInput. Windows only gives four steps here,
//! so they are shown as words, not as a made-up percentage.

use super::{Charge, Device, Kind, Scan};
use windows_sys::Win32::UI::Input::XboxController::*;

pub fn scan(out: &mut Scan) {
    for pad in 0..4u32 {
        let mut b: XINPUT_BATTERY_INFORMATION = unsafe { std::mem::zeroed() };
        if unsafe { XInputGetBatteryInformation(pad, BATTERY_DEVTYPE_GAMEPAD, &mut b) } != 0 {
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
