//! Logitech over HID++ 2.0: any LIGHTSPEED, Unifying or Bolt receiver, and devices
//! plugged in by cable or paired over Bluetooth. No model list needed, the device says what it is.

use super::hid::{HidInfo, Port};
use super::{Charge, Device, Kind, Scan};
use std::collections::HashMap;
use std::time::{Duration, Instant};

pub const VENDOR: u16 = 0x046D;
/// Marks our requests, so answers meant for G HUB are not mistaken for ours.
const SOFTWARE_ID: u8 = 0x0B;
const LONG: u8 = 0x11;
/// How often to look on empty slots. Waking a mouse behind a receiver sends no signal, so this
/// is on nearly every full read.
const RESCAN: Duration = Duration::from_secs(55);

const UNIFIED_BATTERY: u16 = 0x1004;
const BATTERY_STATUS: u16 = 0x1000;
const BATTERY_VOLTAGE: u16 = 0x1001;
const HEADSET_VOLTAGE: u16 = 0x1F20;

#[derive(Clone)]
struct Known {
    name: String,
    kind: Kind,
    feature: u16,
    index: u8,
}

#[derive(Default)]
pub struct Logitech {
    /// Devices already identified, by HID path and slot.
    known: HashMap<(String, u8), Known>,
    scanned: HashMap<String, Instant>,
}

fn call(port: &Port, slot: u8, index: u8, function: u8, args: &[u8], ms: u64) -> Option<Vec<u8>> {
    let mut msg = [0u8; 20];
    msg[..4].copy_from_slice(&[LONG, slot, index, (function << 4) | SOFTWARE_ID]);
    msg[4..4 + args.len()].copy_from_slice(args);
    if !port.write(&msg) {
        return None;
    }
    port.wait_for(ms, |r| match r {
        // Some Bluetooth devices answer as 0 when asked as 0xFF.
        // An error answer (0xFF, or 0x8F from the receiver) names the request it is about.
        [_, s, 0xFF | 0x8F, i, f, ..] if (*s == slot || *s == !slot) && *i == index && *f == msg[3] => Some(None),
        [_, s, i, f, ..] if (*s == slot || *s == !slot) && *i == index && *f == msg[3] && r.len() >= 8 => Some(Some(r[4..].to_vec())),
        _ => None,
    })?
}

fn feature_index(port: &Port, slot: u8, feature: u16, ms: u64) -> Option<u8> {
    call(port, slot, 0, 0, &feature.to_be_bytes(), ms).map(|r| r[0])
}

fn identify(port: &Port, slot: u8) -> Option<Known> {
    // The first question also tells whether anything is on this slot.
    let mut found = None;
    for feature in [UNIFIED_BATTERY, BATTERY_STATUS, BATTERY_VOLTAGE, HEADSET_VOLTAGE] {
        let index = feature_index(port, slot, feature, 350)?;
        if index != 0 {
            found = Some((feature, index));
            break;
        }
    }
    let (feature, index) = found?;
    let (mut name, mut kind) = (String::new(), if feature == HEADSET_VOLTAGE { Kind::Headset } else { Kind::Mouse });
    if let Some(i) = feature_index(port, slot, 0x0005, 350).filter(|i| *i != 0) {
        let len = call(port, slot, i, 0, &[], 350).map_or(0, |r| r[0] as usize);
        let mut raw = Vec::new();
        while raw.len() < len {
            let Some(part) = call(port, slot, i, 1, &[raw.len() as u8], 350) else { break };
            raw.extend_from_slice(&part);
        }
        raw.truncate(len);
        name = String::from_utf8_lossy(&raw).trim_matches(|c: char| c == '\0' || c.is_whitespace()).to_string();
        if let Some(r) = call(port, slot, i, 2, &[], 350) {
            kind = match r[0] {
                0 | 2 => Kind::Keyboard,
                3 | 4 | 5 => Kind::Mouse,
                8 => Kind::Headset,
                _ => kind,
            };
        }
    }
    if name.is_empty() {
        name = format!("Logitech {}", kind.word());
    } else if !name.to_lowercase().contains("logi") {
        name = format!("Logitech {name}");
    }
    Some(Known { name, kind, feature, index })
}

/// Millivolts at 1, 5, 10, 20 ... 100%, for mice and keyboards and for headsets.
const MOUSE_CURVE: [u16; 12] = [3537, 3646, 3671, 3717, 3751, 3778, 3811, 3859, 3922, 3989, 4067, 4186];
const HEADSET_CURVE: [u16; 12] = [3399, 3525, 3543, 3576, 3608, 3640, 3674, 3712, 3757, 3820, 3937, 4030];

/// Rough charge from the battery voltage, between the measured points.
fn from_millivolts(curve: &[u16; 12], mv: u16) -> u8 {
    const PERCENT: [f32; 12] = [1.0, 5.0, 10.0, 20.0, 30.0, 40.0, 50.0, 60.0, 70.0, 80.0, 90.0, 100.0];
    if mv <= curve[0] {
        return 1;
    }
    for i in 1..curve.len() {
        if mv <= curve[i] {
            let t = (mv - curve[i - 1]) as f32 / (curve[i] - curve[i - 1]) as f32;
            return (PERCENT[i - 1] + t * (PERCENT[i] - PERCENT[i - 1])).round() as u8;
        }
    }
    100
}

/// (percent, charging) from the answer to a battery question.
pub fn parse_battery(feature: u16, r: &[u8]) -> Option<(u8, bool)> {
    let mv = || u16::from_be_bytes([r[0], r[1]]);
    match feature {
        UNIFIED_BATTERY => {
            // Models that cannot count percent only set one of the level bits.
            let level = match r[0] {
                1..=100 => r[0],
                _ if r[1] & 8 != 0 => 100,
                _ if r[1] & 4 != 0 => 55,
                _ if r[1] & 2 != 0 => 15,
                _ if r[1] & 1 != 0 => 5,
                _ => return None,
            };
            Some((level, matches!(r[2], 1..=3)))
        }
        BATTERY_STATUS => {
            let charging = matches!(r[2], 1..=4);
            match r[0] {
                1..=100 => Some((r[0], charging)),
                _ if r[2] == 3 => Some((100, true)),
                _ => None,
            }
        }
        BATTERY_VOLTAGE => (2500..=5000).contains(&mv()).then(|| (from_millivolts(&MOUSE_CURVE, mv()), r[2] & 0x80 != 0)),
        HEADSET_VOLTAGE => (r[2] & 1 != 0 && (2500..=5000).contains(&mv())).then(|| (from_millivolts(&HEADSET_CURVE, mv()), r[2] & 2 != 0)),
        _ => None,
    }
}

impl Logitech {
    /// Forget when receivers were last searched, so new devices show up at once.
    pub fn rescan(&mut self) {
        self.scanned.clear();
    }

    pub fn scan(&mut self, all: &[HidInfo], out: &mut Scan) {
        self.known.retain(|(p, _), _| all.iter().any(|i| i.path == *p));
        self.scanned.retain(|p, _| all.iter().any(|i| i.path == *p));
        for info in all.iter().filter(|i| i.vid == VENDOR && i.is_vendor_page()) {
            if info.pid == 0x0AF7 {
                pro_x2_headset(info, out);
            } else if info.output_len == 20 && info.input_len == 20 {
                self.scan_port(info, out);
            }
        }
    }

    fn scan_port(&mut self, info: &HidInfo, out: &mut Scan) {
        let Some(port) = Port::open(info) else { return };
        let full = self.scanned.get(&info.path).is_none_or(|t| t.elapsed() > RESCAN);
        // Receivers are C5xx and hold up to six devices. Anything else answers for itself on 0xFF.
        let slots: &[u8] = if info.pid >> 8 == 0xC5 { &[1, 2, 3, 4, 5, 6] } else { &[0xFF] };
        for &slot in slots {
            let key = (info.path.clone(), slot);
            let id = format!("logitech:{}:{slot}", info.path);
            if !self.known.contains_key(&key) {
                if !full {
                    continue;
                }
                match identify(&port, slot) {
                    Some(k) => self.known.insert(key.clone(), k),
                    None => continue,
                };
            }
            let k = &self.known[&key];
            let function = if k.feature == UNIFIED_BATTERY { 1 } else { 0 };
            let answer = call(&port, slot, k.index, function, &[], 600);
            // These models stop counting while they charge.
            if k.feature == BATTERY_STATUS && answer.as_ref().is_some_and(|r| r[0] == 0 && matches!(r[2], 1 | 2 | 4)) {
                out.charging.push(id);
                continue;
            }
            match answer.and_then(|r| parse_battery(k.feature, &r)) {
                Some((percent, charging)) => out.found.push(Device {
                    id, name: k.name.clone(), kind: k.kind, charge: Charge::Percent(percent), charging, asleep: None,
                }),
                None => out.silent.push(id),
            }
        }
        if full {
            self.scanned.insert(info.path.clone(), Instant::now());
        }
    }
}

/// The PRO X 2 LIGHTSPEED headset speaks its own dialect.
fn pro_x2_headset(info: &HidInfo, out: &mut Scan) {
    if info.page != 0xFFA0 {
        return;
    }
    let Some(port) = Port::open(info) else { return };
    if !port.write(&[0x51, 0x08, 0x00, 0x03, 0x1A, 0x00, 0x03, 0x00, 0x04, 0x0A]) {
        return;
    }
    let got = port.wait_for(800, |r| (r.len() >= 13 && r[0] == 0x51 && r[1] == 0x0B && r[8] == 0x04).then(|| (r[10], r[12] == 2)));
    if let Some((p @ 0..=100, charging)) = got {
        out.found.push(Device {
            id: format!("logitech:{}", info.path), name: "Logitech PRO X 2 LIGHTSPEED".into(), kind: Kind::Headset,
            charge: Charge::Percent(p), charging, asleep: None,
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unified_battery() {
        // The answer a real PRO X2 SUPERSTRIKE gave at 54%.
        assert_eq!(parse_battery(UNIFIED_BATTERY, &[0x36, 0x04, 0, 0]), Some((54, false)));
        assert_eq!(parse_battery(UNIFIED_BATTERY, &[0x36, 0x04, 1, 1]), Some((54, true)));
        assert_eq!(parse_battery(UNIFIED_BATTERY, &[0, 0x02, 0, 0]), Some((15, false)));
        assert_eq!(parse_battery(UNIFIED_BATTERY, &[0, 0, 0, 0]), None);
    }

    #[test]
    fn older_batteries() {
        assert_eq!(parse_battery(BATTERY_STATUS, &[50, 20, 0, 0]), Some((50, false)));
        assert_eq!(parse_battery(BATTERY_STATUS, &[0, 0, 3, 0]), Some((100, true)));
        assert_eq!(parse_battery(BATTERY_VOLTAGE, &[0x0E, 0xE3, 0x80, 0]), Some((50, true)));
        assert_eq!(parse_battery(BATTERY_VOLTAGE, &[0, 0, 0, 0]), None);
        assert_eq!(parse_battery(HEADSET_VOLTAGE, &[0x0E, 0x5A, 3, 0]), Some((50, true)));
        assert_eq!(parse_battery(HEADSET_VOLTAGE, &[0x0E, 0x5A, 0, 0]), None);
        assert_eq!((from_millivolts(&MOUSE_CURVE, 3000), from_millivolts(&MOUSE_CURVE, 4200)), (1, 100));
    }
}
