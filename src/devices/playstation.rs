//! DualSense, DualSense Edge and DualShock 4, by cable or Bluetooth.

use super::hid::{HidInfo, Port};
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use super::{Charge, Device, Kind, Scan};

pub const VENDOR: u16 = 0x054C;

/// Whether we may switch controllers on Bluetooth to their extended reports, the only ones with
/// the battery in them. Other programs that use DirectInput can then no longer read the controller
/// until it is turned off and on, so the user has to ask for it.
pub static WAKE_BLUETOOTH: AtomicBool = AtomicBool::new(false);

fn model(pid: u16) -> Option<(&'static str, bool)> {
    Some(match pid {
        0x0CE6 => ("DualSense controller", true),
        0x0DF2 => ("DualSense Edge controller", true),
        0x05C4 | 0x09CC | 0x0BA0 => ("DualShock 4 controller", false),
        _ => return None,
    })
}

/// (percent, charging) from an input report. None for the short Bluetooth report, which has no battery.
pub fn parse(dualsense: bool, bluetooth: bool, r: &[u8]) -> Option<(u8, bool)> {
    let steps = |n: u8| (n * 10 + 5).min(100);
    if dualsense {
        let b = match (bluetooth, r.first()?) {
            (false, 0x01) => *r.get(53)?,
            (true, 0x31) => *r.get(54)?,
            _ => return None,
        };
        match b >> 4 {
            0 => Some((steps((b & 15).min(10)), false)),
            1 => Some((steps((b & 15).min(10)), true)),
            2 => Some((100, true)),
            _ => None,
        }
    } else {
        let b = match (bluetooth, r.first()?) {
            (false, 0x01) => *r.get(30)?,
            (true, 0x11..=0x19) => *r.get(32)?,
            _ => return None,
        };
        let (level, cable) = (b & 15, b & 16 != 0);
        match (level, cable) {
            (0..=9, _) => Some((steps(level), cable)),
            (10 | 11, _) => Some((100, cable)),
            _ => None,
        }
    }
}

/// The address in a pairing report (last byte first), written as 12 hex digits.
fn mac_from_report(r: &[u8]) -> Option<String> {
    mac(&r.get(1..7)?.iter().rev().map(|b| format!("{b:02x}")).collect::<String>())
}

/// The 12 hex digits of an address however it is written. None if it is not one, or all zeros.
fn mac(s: &str) -> Option<String> {
    let s: String = s.chars().filter(|c| !matches!(c, ':' | '-')).collect::<String>().to_ascii_lowercase();
    (s.len() == 12 && s.chars().all(|c| c.is_ascii_hexdigit()) && s.chars().any(|c| c != '0')).then_some(s)
}

pub fn scan(all: &[HidInfo], out: &mut Scan) {
    // By cable first: a controller connected both ways is only shown once, as charging.
    for bluetooth in [false, true] {
        for info in all.iter().filter(|i| i.vid == VENDOR && i.page == 1 && i.usage == 5 && i.is_bluetooth() == bluetooth) {
            let Some((name, dualsense)) = model(info.pid) else { continue };
            let Some(port) = Port::open(info) else { continue };
            // Reading any feature report over Bluetooth would switch the controller, see above.
            let address = if bluetooth {
                port.serial().and_then(|s| mac(&s))
            } else {
                port.get_feature(if dualsense { 0x09 } else { 0x12 }).and_then(|r| mac_from_report(&r))
            };
            let mut id = format!("sony:{}", address.as_deref().unwrap_or(&info.path));
            if out.found.iter().any(|d| d.id == id) {
                if bluetooth {
                    continue;
                }
                // Copies of these controllers can all have the same address.
                id = format!("sony:{}", info.path);
            }
            // The PS4 wireless adapter keeps sending empty reports when no controller is on.
            let absent = |r: &[u8]| info.pid == 0x0BA0 && r.get(31).is_none_or(|b| b & 4 != 0);
            let mut got = port.wait_for(150, |r| if absent(r) { None } else { parse(dualsense, bluetooth, r) });
            if got.is_none() && bluetooth && WAKE_BLUETOOTH.load(Relaxed) {
                // Reading the calibration is what switches it. Steam and many games do the same.
                port.get_feature(if dualsense { 0x05 } else { 0x02 });
                got = port.wait_for(400, |r| parse(dualsense, bluetooth, r));
            }
            if let Some((percent, charging)) = got {
                out.found.push(Device {
                    id, name: name.into(), kind: Kind::Controller,
                    charge: Charge::Percent(percent), charging, asleep: None,
                });
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn report(len: usize, id: u8, at: usize, v: u8) -> Vec<u8> {
        let mut r = vec![0; len];
        r[0] = id;
        r[at] = v;
        r
    }

    #[test]
    fn dualsense() {
        assert_eq!(parse(true, false, &report(64, 0x01, 53, 0x06)), Some((65, false)));
        assert_eq!(parse(true, true, &report(78, 0x31, 54, 0x13)), Some((35, true)));
        assert_eq!(parse(true, true, &report(78, 0x31, 54, 0x2A)), Some((100, true)));
        assert_eq!(parse(true, true, &report(10, 0x01, 5, 0)), None);
    }

    #[test]
    fn same_address_both_ways() {
        let cable = mac_from_report(&[0x09, 0x56, 0x34, 0x12, 0xAB, 0x51, 0xA0, 0x08]);
        assert_eq!(cable.as_deref(), Some("a051ab123456"));
        assert_eq!(cable, mac("A0:51:AB:12:34:56"));
        assert_eq!(cable, mac("a051ab123456"));
        assert_eq!(mac_from_report(&[0x12, 0, 0, 0, 0, 0, 0]), None);
        assert_eq!((mac(""), mac("not a serial")), (None, None));
    }

    #[test]
    fn dualshock() {
        assert_eq!(parse(false, false, &report(64, 0x01, 30, 0x07)), Some((75, false)));
        assert_eq!(parse(false, true, &report(78, 0x11, 32, 0x1B)), Some((100, true)));
    }
}
