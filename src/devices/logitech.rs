//! Logitech over HID++ 2.0: any LIGHTSPEED, Unifying or Bolt receiver, and devices
//! plugged in by cable or paired over Bluetooth. No model list needed, the device says what it is.

use super::hid::{HidInfo, Port};
use super::{Charge, Device, Kind, Scan};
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

/// An identified device.
struct Known {
    slot: u8,
    name: String,
    kind: Kind,
    feature: u16,
    index: u8,
    /// False when it went quiet before telling its name or type.
    complete: bool,
    /// Whether the last question got no usable answer.
    silent: bool,
}

/// One receiver, or a device that answers for itself.
struct Receiver {
    path: String,
    scanned: Option<Instant>,
    known: Vec<Known>,
}

#[derive(Default)]
pub struct Logitech {
    receivers: Vec<Receiver>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Answer {
    Data([u8; 16]),
    /// The device is awake but does not know this question.
    Error,
    /// Nothing came, or the receiver says it cannot reach the device.
    Silent,
}

/// What a report says about the question sent as `slot index function`. None if it is about another.
fn answer(slot: u8, index: u8, function: u8, r: &[u8]) -> Option<Answer> {
    // Some Bluetooth devices answer as 0 when asked as 0xFF.
    let ours = |s: u8, i: u8, f: u8| (s == slot || s == !slot) && i == index && f == function;
    match *r {
        // An error answer (0xFF, or 0x8F from the receiver) names the request it is about.
        [_, s, 0xFF, i, f, ..] if ours(s, i, f) => Some(Answer::Error),
        [_, s, 0x8F, i, f, ..] if ours(s, i, f) => Some(Answer::Silent),
        [_, s, i, f, ..] if ours(s, i, f) && r.len() >= 8 => {
            let mut data = [0u8; 16];
            let n = (r.len() - 4).min(16);
            data[..n].copy_from_slice(&r[4..4 + n]);
            Some(Answer::Data(data))
        }
        _ => None,
    }
}

impl Known {
    /// Whether to ask again what this is: another device can be paired to the same slot, and an
    /// update can move the battery question.
    fn doubtful(&self, answer: &Answer, usable: bool, full: bool) -> bool {
        match answer {
            Answer::Silent => false,
            Answer::Error => true,
            Answer::Data(_) => !usable || self.silent || (full && !self.complete),
        }
    }

    /// Takes over what was learned now, but keeps the better name if the device did not tell it again.
    fn update(&mut self, mut new: Known) {
        if !new.complete && (new.feature, new.index) == (self.feature, self.index) {
            std::mem::swap(&mut new.name, &mut self.name);
            new.kind = self.kind;
        }
        *self = new;
    }

    fn ask(&self, port: &Port) -> (Answer, Option<(Charge, bool)>) {
        let a = call(port, self.slot, self.index, if self.feature == UNIFIED_BATTERY { 1 } else { 0 }, &[], 600);
        let level = if let Answer::Data(r) = &a { parse_battery(self.feature, r) } else { None };
        (a, level)
    }
}

fn call(port: &Port, slot: u8, index: u8, function: u8, args: &[u8], ms: u64) -> Answer {
    let mut msg = [0u8; 20];
    msg[..4].copy_from_slice(&[LONG, slot, index, (function << 4) | SOFTWARE_ID]);
    msg[4..4 + args.len()].copy_from_slice(args);
    if !port.write(&msg) {
        return Answer::Silent;
    }
    port.wait_for(ms, |r| answer(slot, index, msg[3], r)).unwrap_or(Answer::Silent)
}

fn feature_index(port: &Port, slot: u8, feature: u16) -> Answer {
    call(port, slot, 0, 0, &feature.to_be_bytes(), 350)
}

fn identify(port: &Port, slot: u8) -> Option<Known> {
    // The first question also tells whether anything is on this slot.
    let mut found = None;
    for feature in [UNIFIED_BATTERY, BATTERY_STATUS, BATTERY_VOLTAGE, HEADSET_VOLTAGE] {
        let Answer::Data(r) = feature_index(port, slot, feature) else { return None };
        if r[0] != 0 {
            found = Some((feature, r[0]));
            break;
        }
    }
    let (feature, index) = found?;
    let mut raw = Vec::new();
    let mut kind = if feature == HEADSET_VOLTAGE { Kind::Headset } else { Kind::Mouse };
    let mut complete = true;
    let mut ask = |index, function, args: &[u8]| match call(port, slot, index, function, args, 350) {
        Answer::Data(r) => Some(r),
        a => {
            complete &= a != Answer::Silent;
            None
        }
    };
    if let Some(i) = ask(0, 0, &[0, 5]).map(|r| r[0]).filter(|i| *i != 0) {
        let len = ask(i, 0, &[]).map_or(0, |r| r[0] as usize);
        while raw.len() < len {
            let Some(part) = ask(i, 1, &[raw.len() as u8]) else { break };
            raw.extend_from_slice(&part);
        }
        raw.truncate(len);
        if let Some(r) = ask(i, 2, &[]) {
            kind = match r[0] {
                0 | 2 => Kind::Keyboard,
                3 | 4 | 5 => Kind::Mouse,
                8 => Kind::Headset,
                _ => kind,
            };
        }
    }
    let mut name = String::from_utf8_lossy(&raw).trim_matches(|c: char| c == '\0' || c.is_whitespace()).to_string();
    if name.is_empty() {
        name = format!("Logitech {}", kind.word());
    } else if !name.to_lowercase().contains("logi") {
        name = format!("Logitech {name}");
    }
    Some(Known { slot, name, kind, feature, index, complete, silent: false })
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

/// (level, charging) from the answer to a battery question. Some models stop counting while they
/// charge, their level is then unknown.
fn parse_battery(feature: u16, r: &[u8; 16]) -> Option<(Charge, bool)> {
    let mv = u16::from_be_bytes([r[0], r[1]]);
    let measured = (2500..=5000).contains(&mv);
    let (level, charging) = match feature {
        UNIFIED_BATTERY => {
            let charging = matches!(r[2], 1..=3);
            // Models that cannot count percent only set one of the level bits.
            let level = match r[0] {
                1..=100 => r[0],
                _ if r[1] & 8 != 0 => 100,
                _ if r[1] & 4 != 0 => 55,
                _ if r[1] & 2 != 0 => 15,
                _ if r[1] & 1 != 0 => 5,
                0 if charging => return Some((Charge::Unknown, true)),
                _ => return None,
            };
            (level, charging)
        }
        BATTERY_STATUS => match (r[0], r[2]) {
            (1..=100, state) => (r[0], matches!(state, 1..=4)),
            (_, 3) => (100, true),
            (0, 1 | 2 | 4) => return Some((Charge::Unknown, true)),
            _ => return None,
        },
        BATTERY_VOLTAGE if measured => (from_millivolts(&MOUSE_CURVE, mv), r[2] & 0x80 != 0),
        HEADSET_VOLTAGE if measured && r[2] & 1 != 0 => (from_millivolts(&HEADSET_CURVE, mv), r[2] & 2 != 0),
        _ => return None,
    };
    Some((Charge::Percent(level), charging))
}

impl Logitech {
    /// Forget when receivers were last searched, so new devices show up at once.
    pub fn rescan(&mut self) {
        self.receivers.iter_mut().for_each(|r| r.scanned = None);
    }

    pub fn scan(&mut self, all: &[HidInfo], out: &mut Scan) {
        self.receivers.retain(|r| all.iter().any(|i| i.path == r.path));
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
        let at = self.receivers.iter().position(|r| r.path == info.path).unwrap_or_else(|| {
            self.receivers.push(Receiver { path: info.path.clone(), scanned: None, known: Vec::new() });
            self.receivers.len() - 1
        });
        let receiver = &mut self.receivers[at];
        let full = receiver.scanned.is_none_or(|t| t.elapsed() > RESCAN);
        // Receivers are C5xx and hold up to six devices. Anything else answers for itself on 0xFF.
        let slots: &[u8] = if info.pid >> 8 == 0xC5 { &[1, 2, 3, 4, 5, 6] } else { &[0xFF] };
        for &slot in slots {
            let i = match receiver.known.iter().position(|k| k.slot == slot) {
                Some(i) => i,
                None if !full => continue,
                None => {
                    let Some(k) = identify(&port, slot) else { continue };
                    receiver.known.push(k);
                    receiver.known.len() - 1
                }
            };
            let k = &mut receiver.known[i];
            let (answer, mut level) = k.ask(&port);
            if k.doubtful(&answer, level.is_some(), full) {
                match identify(&port, slot) {
                    Some(new) => {
                        k.update(new);
                        level = k.ask(&port).1;
                    }
                    // A level from a device that may be another one does not count.
                    None if k.silent => level = None,
                    None => {}
                }
            }
            k.silent = level.is_none();
            let id = format!("logitech:{}:{slot}", info.path);
            let Some((charge, charging)) = level else {
                out.silent.push(id);
                continue;
            };
            let list = if charge == Charge::Unknown { &mut out.charging } else { &mut out.found };
            list.push(Device { id, name: k.name.clone(), kind: k.kind, charge, charging, asleep: None });
        }
        if full {
            receiver.scanned = Some(Instant::now());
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
    let got = port.wait_for(800, |r| (r.len() >= 13 && r[0] == 0x51 && r[1] == 0x0B && r[8] == 0x04).then(|| (r[10], matches!(r[12], 1 | 2))));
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

    fn battery(feature: u16, start: &[u8]) -> Option<(Charge, bool)> {
        let mut r = [0u8; 16];
        r[..start.len()].copy_from_slice(start);
        parse_battery(feature, &r)
    }

    fn level(p: u8, charging: bool) -> Option<(Charge, bool)> {
        Some((Charge::Percent(p), charging))
    }

    fn known(name: &str, index: u8, complete: bool, silent: bool) -> Known {
        Known { slot: 1, name: name.into(), kind: Kind::Keyboard, feature: UNIFIED_BATTERY, index, complete, silent }
    }

    #[test]
    fn unified_battery() {
        // The answer a real PRO X2 SUPERSTRIKE gave at 54%.
        assert_eq!(battery(UNIFIED_BATTERY, &[0x36, 0x04, 0, 0]), level(54, false));
        assert_eq!(battery(UNIFIED_BATTERY, &[0x36, 0x04, 1, 1]), level(54, true));
        assert_eq!(battery(UNIFIED_BATTERY, &[0, 0x02, 0, 0]), level(15, false));
        assert_eq!(battery(UNIFIED_BATTERY, &[0, 0, 0, 0]), None);
        assert_eq!(battery(UNIFIED_BATTERY, &[0, 0, 1, 1]), Some((Charge::Unknown, true)));
    }

    #[test]
    fn older_batteries() {
        assert_eq!(battery(BATTERY_STATUS, &[50, 20, 0, 0]), level(50, false));
        assert_eq!(battery(BATTERY_STATUS, &[0, 0, 3, 0]), level(100, true));
        assert_eq!(battery(BATTERY_STATUS, &[0, 0, 1, 0]), Some((Charge::Unknown, true)));
        assert_eq!(battery(BATTERY_STATUS, &[0, 0, 0, 0]), None);
        assert_eq!(battery(BATTERY_VOLTAGE, &[0x0E, 0xE3, 0x80, 0]), level(50, true));
        assert_eq!(battery(BATTERY_VOLTAGE, &[0, 0, 0, 0]), None);
        assert_eq!(battery(HEADSET_VOLTAGE, &[0x0E, 0x5A, 3, 0]), level(50, true));
        assert_eq!(battery(HEADSET_VOLTAGE, &[0x0E, 0x5A, 0, 0]), None);
        assert_eq!((from_millivolts(&MOUSE_CURVE, 3000), from_millivolts(&MOUSE_CURVE, 4200)), (1, 100));
    }

    #[test]
    fn tells_answers_apart() {
        let ask = |r: &[u8]| answer(1, 6, 0x1B, r);
        assert!(matches!(ask(&[0x11, 1, 6, 0x1B, 54, 4, 0, 0]), Some(Answer::Data(d)) if d[..2] == [54, 4]));
        assert_eq!(ask(&[0x11, 1, 0xFF, 6, 0x1B, 7, 0, 0]), Some(Answer::Error));
        assert_eq!(ask(&[0x11, 1, 0x8F, 6, 0x1B, 9, 0, 0]), Some(Answer::Silent));
        // For another program, another slot, another feature.
        assert_eq!(ask(&[0x11, 1, 6, 0x1A, 54, 4, 0, 0]), None);
        assert_eq!(ask(&[0x11, 2, 6, 0x1B, 54, 4, 0, 0]), None);
        assert_eq!(ask(&[0x11, 1, 0xFF, 5, 0x1B, 7, 0, 0]), None);
        // Asked as 0xFF, answered as 0.
        assert!(matches!(answer(0xFF, 6, 0x1B, &[0x11, 0, 6, 0x1B, 54, 4, 0, 0]), Some(Answer::Data(_))));
    }

    #[test]
    fn when_to_identify_again() {
        let data = Answer::Data([0; 16]);
        let (fine, quiet, partial) = (known("K", 6, true, false), known("K", 6, true, true), known("K", 6, false, false));
        assert!(!fine.doubtful(&data, true, true));
        assert!(fine.doubtful(&data, false, false));
        assert!(fine.doubtful(&Answer::Error, false, false));
        assert!(!quiet.doubtful(&Answer::Silent, false, true));
        assert!(quiet.doubtful(&data, true, false));
        assert!(partial.doubtful(&data, true, true) && !partial.doubtful(&data, true, false));
    }

    #[test]
    fn keeps_the_better_name() {
        let mut k = known("Logitech MX Keys", 6, true, true);
        k.update(known("Logitech mouse", 6, false, false));
        assert_eq!((k.name.as_str(), k.complete), ("Logitech MX Keys", false));
        k.update(known("Logitech M720", 8, false, false));
        assert_eq!(k.name, "Logitech M720");
    }
}
