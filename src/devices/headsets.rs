//! Wireless headsets and mice that answer one fixed question with their battery:
//! SteelSeries, HyperX and the older Corsair headsets. One table row per family.

use super::hid::{HidInfo, Port};
use super::{Charge, Device, Kind, Scan};

pub const STEELSERIES: u16 = 0x1038;
pub const HP: u16 = 0x03F0;
pub const KINGSTON: u16 = 0x0951;
pub const CORSAIR: u16 = 0x1B1C;

/// (percent, charging), or None when the receiver answers but the device is off.
type Parsed = Option<(u8, bool)>;

struct Family {
    vid: u16,
    models: &'static [(u16, &'static str)],
    kind: Kind,
    /// USB interface to use, and the usage page when several share it (0 = any vendor page).
    interface: u8,
    page: u16,
    /// Report id first. Report id 0 is dropped from answers, so offsets match either way.
    ask: &'static [u8],
    parse: fn(u16, &[u8]) -> Reply,
}

enum Reply {
    /// Not the answer to our question, keep reading.
    Other,
    Is(Parsed),
}
use Reply::{Is, Other};

fn scale(v: u8, min: u8, max: u8) -> u8 {
    ((v.clamp(min, max) - min) as f32 / (max - min) as f32 * 100.0).round() as u8
}

fn percent(v: u8, charging: bool) -> Parsed {
    (1..=100).contains(&v).then_some((v, charging))
}

fn nova_7(pid: u16, r: &[u8]) -> Reply {
    if r.len() < 4 || r[0] != 0xB0 {
        return Other;
    }
    if r[3] == 0 {
        return Is(None);
    }
    let charging = matches!(r[3], 1 | 2);
    // Before the 2026 firmware these only counted in quarters.
    let quarters = matches!(pid, 0x2202 | 0x2206 | 0x220A | 0x223A | 0x227A | 0x22A4);
    Is(if quarters { Some((scale(r[2], 0, 4), charging)) } else { percent(r[2], charging) })
}

fn nova_5(_: u16, r: &[u8]) -> Reply {
    if r.len() < 5 || r[0] != 0xB0 {
        return Other;
    }
    Is(if r[1] == 2 { None } else { percent(r[3], r[4] == 1) })
}

fn arctis_7_plus(_: u16, r: &[u8]) -> Reply {
    if r.len() < 4 || r[0] != 0xB0 {
        return Other;
    }
    Is((r[1] != 1).then(|| (scale(r[2], 0, 4), r[3] == 1)))
}

fn nova_pro(_: u16, r: &[u8]) -> Reply {
    if r.len() < 16 || r[1] != 0xB0 {
        return Other;
    }
    Is((r[15] != 1).then(|| (scale(r[6], 0, 8), r[15] == 2)))
}

fn arctis_1(_: u16, r: &[u8]) -> Reply {
    if r.len() < 4 || r[1] != 0x12 {
        return Other;
    }
    Is(if r[2] == 1 { None } else { percent(r[3], false) })
}

fn arctis_7(_: u16, r: &[u8]) -> Reply {
    if r.len() < 3 || r[1] != 0x18 {
        return Other;
    }
    Is(percent(r[2], false))
}

fn arctis_9(_: u16, r: &[u8]) -> Reply {
    if r.len() < 5 || r[3] == 0 {
        return Is(None);
    }
    Is(Some((scale(r[3], 0x64, 0x9A), r[4] == 1)))
}

fn steel_mouse(_: u16, r: &[u8]) -> Reply {
    if r.len() < 2 || !matches!(r[0], 0x92 | 0xD2) {
        return Other;
    }
    let level = (r[1] & 0x7F).saturating_sub(1).saturating_mul(5);
    Is(percent(level, r[1] & 0x80 != 0))
}

fn rival(_: u16, r: &[u8]) -> Reply {
    if r.len() < 3 {
        return Other;
    }
    Is(percent(r[0], r[2] != 0))
}

fn corsair_void(_: u16, r: &[u8]) -> Reply {
    if r.len() < 5 || r[0] != 0x64 {
        return Other;
    }
    // The top bit of the level says the microphone is up.
    Is(if matches!(r[4], 1 | 2 | 4 | 5) { percent(r[2] & 0x7F, r[4] >= 4) } else { None })
}

const NOVA_7: &[(u16, &str)] = &[
    (0x2202, "Arctis Nova 7"), (0x22A1, "Arctis Nova 7"), (0x227E, "Arctis Nova 7 Gen 2"), (0x2206, "Arctis Nova 7X"),
    (0x2258, "Arctis Nova 7X"), (0x229E, "Arctis Nova 7X"), (0x22AD, "Arctis Nova 7X"), (0x223A, "Arctis Nova 7"),
    (0x22A9, "Arctis Nova 7"), (0x227A, "Arctis Nova 7"), (0x22A4, "Arctis Nova 7X"), (0x22A5, "Arctis Nova 7X"),
    (0x220A, "Arctis Nova 7P"), (0x22A7, "Arctis Nova 7P"), (0x2298, "Arctis Nova 7P"),
];

const FAMILIES: &[Family] = &[
    Family { vid: STEELSERIES, models: NOVA_7, kind: Kind::Headset, interface: 3, page: 0xFFC0, ask: &[0, 0xB0], parse: nova_7 },
    Family {
        vid: STEELSERIES, kind: Kind::Headset, interface: 3, page: 0xFFC0, ask: &[0, 0xB0], parse: nova_5,
        models: &[(0x2232, "Arctis Nova 5"), (0x2253, "Arctis Nova 5X"), (0x2269, "Arctis Nova 3P"), (0x226D, "Arctis Nova 3X")],
    },
    Family {
        vid: STEELSERIES, kind: Kind::Headset, interface: 3, page: 0xFFC0, ask: &[0, 0xB0], parse: arctis_7_plus,
        models: &[(0x220E, "Arctis 7+"), (0x2212, "Arctis 7P+"), (0x2216, "Arctis 7X+"), (0x2236, "Arctis 7+")],
    },
    Family {
        vid: STEELSERIES, kind: Kind::Headset, interface: 4, page: 0, ask: &[0x06, 0xB0], parse: nova_pro,
        models: &[(0x12E0, "Arctis Nova Pro Wireless"), (0x12E5, "Arctis Nova Pro Wireless X")],
    },
    Family {
        vid: STEELSERIES, kind: Kind::Headset, interface: 3, page: 0xFF43, ask: &[0x06, 0x12], parse: arctis_1,
        models: &[(0x12B3, "Arctis 1 Wireless"), (0x12B6, "Arctis 1 Wireless"), (0x12D7, "Arctis 7X"), (0x12D5, "Arctis 7P")],
    },
    Family {
        vid: STEELSERIES, kind: Kind::Headset, interface: 5, page: 0xFF43, ask: &[0x06, 0x18], parse: arctis_7,
        models: &[(0x1260, "Arctis 7"), (0x12AD, "Arctis 7"), (0x1252, "Arctis Pro"), (0x1280, "Arctis Pro")],
    },
    Family {
        vid: STEELSERIES, kind: Kind::Headset, interface: 0, page: 0, ask: &[0, 0x20], parse: arctis_9,
        models: &[(0x12C2, "Arctis 9"), (0x12C4, "Arctis 9")],
    },
    Family {
        vid: STEELSERIES, kind: Kind::Mouse, interface: 3, page: 0, ask: &[0, 0xD2], parse: steel_mouse,
        models: &[
            (0x1838, "Aerox 3 Wireless"), (0x1878, "Aerox 3 Wireless"), (0x1852, "Aerox 5 Wireless"), (0x185C, "Aerox 5 Wireless"),
            (0x1860, "Aerox 5 Wireless"), (0x1858, "Aerox 9 Wireless"), (0x1874, "Aerox 9 Wireless"), (0x1840, "Prime Wireless"),
            (0x1848, "Prime Mini Wireless"),
        ],
    },
    Family {
        // The same mice while charging on their cable.
        vid: STEELSERIES, kind: Kind::Mouse, interface: 3, page: 0, ask: &[0, 0x92], parse: steel_mouse,
        models: &[
            (0x183A, "Aerox 3 Wireless"), (0x187A, "Aerox 3 Wireless"), (0x1854, "Aerox 5 Wireless"), (0x185E, "Aerox 5 Wireless"),
            (0x1862, "Aerox 5 Wireless"), (0x185A, "Aerox 9 Wireless"), (0x1876, "Aerox 9 Wireless"), (0x1842, "Prime Wireless"),
            (0x184A, "Prime Mini Wireless"),
        ],
    },
    Family {
        vid: STEELSERIES, kind: Kind::Mouse, interface: 3, page: 0, ask: &[0, 0xAA, 0x01], parse: rival,
        models: &[(0x1830, "Rival 3 Wireless"), (0x1872, "Rival 3 Wireless Gen 2")],
    },
    Family {
        vid: CORSAIR, kind: Kind::Headset, interface: 3, page: 0xFFC5, ask: &[0xC9, 0x64], parse: corsair_void,
        models: &[
            (0x1B27, "VOID Wireless"), (0x0A14, "VOID PRO Wireless"), (0x0A16, "VOID PRO Wireless"), (0x0A1A, "VOID PRO Wireless"),
            (0x1B23, "VOID Wireless"), (0x1B29, "VOID Wireless"), (0x0A55, "VOID ELITE Wireless"), (0x0A51, "VOID ELITE Wireless"),
            (0x0A52, "VOID ELITE Wireless"), (0x0A75, "VOID ELITE Wireless"), (0x0A2B, "VOID PRO Wireless"),
            (0x0A38, "HS70 Wireless"), (0x0A4F, "HS70 PRO Wireless"),
        ],
    },
];

fn brand(vid: u16) -> &'static str {
    match vid {
        STEELSERIES => "SteelSeries",
        CORSAIR => "Corsair",
        _ => "HyperX",
    }
}

fn device(info: &HidInfo, name: &str, kind: Kind, charge: Charge, charging: bool) -> Device {
    Device { id: format!("{:04x}:{}", info.vid, info.path), name: format!("{} {name}", brand(info.vid)), kind, charge, charging, asleep: None }
}

fn push(out: &mut Scan, info: &HidInfo, name: &str, kind: Kind, got: Parsed) {
    if let Some((p, charging)) = got {
        out.found.push(device(info, name, kind, Charge::Percent(p.min(100)), charging));
    }
}

/// Removes the empty report id Windows adds when a device does not use ids.
fn body(numbered: bool, r: &[u8]) -> &[u8] {
    if numbered { r } else { r.get(1..).unwrap_or(&[]) }
}

pub fn scan(all: &[HidInfo], out: &mut Scan) {
    for info in all.iter().filter(|i| i.is_vendor_page() && i.output_len > 0 && i.input_len > 0) {
        for f in FAMILIES.iter().filter(|f| f.vid == info.vid) {
            let Some(&(pid, name)) = f.models.iter().find(|m| m.0 == info.pid) else { continue };
            if info.interface != Some(f.interface) || (f.page != 0 && f.page != info.page) {
                continue;
            }
            let Some(port) = Port::open(info) else { continue };
            if !port.write(f.ask) {
                continue;
            }
            let got = port.wait_for(600, |r| match (f.parse)(pid, body(f.ask[0] != 0, r)) {
                Is(v) => Some(v),
                Other => None,
            });
            push(out, info, name, f.kind, got.flatten());
        }
    }
    for info in all.iter().filter(|i| matches!(i.vid, HP | KINGSTON) && i.output_len > 0 && i.input_len > 0) {
        // The Cloud Alpha does not measure its battery while it charges.
        let mut charging = false;
        let Some((name, got)) = hyperx(info, &mut charging) else { continue };
        if charging {
            out.charging.push(device(info, name, Kind::Headset, Charge::Unknown, true));
        } else {
            push(out, info, name, Kind::Headset, got);
        }
    }
}

/// HyperX headsets need two or three questions each.
fn hyperx(info: &HidInfo, charging: &mut bool) -> Option<(&'static str, Parsed)> {
    let ask = |port: &Port, msg: &[u8], head: &[(usize, u8)], at: usize| -> Option<u8> {
        if !port.write(msg) {
            return None;
        }
        port.wait_for(600, |r| (r.len() > at && head.iter().all(|&(i, v)| r[i] == v)).then(|| r[at]))
    };
    match (info.vid, info.pid) {
        (HP, 0x0696 | 0x018B) if info.page == 0xFF90 => {
            let port = Port::open(info)?;
            let q = |cmd: u8, at| ask(&port, &[0x06, 0xFF, 0xBB, cmd], &[(0, 0x06), (2, 0xBB), (3, cmd)], at);
            let level = q(2, 7);
            Some(("Cloud II Wireless", level.and_then(|l| percent(l, q(3, 4) == Some(1)))))
        }
        (KINGSTON, 0x1718) if info.output_len >= 17 => {
            let port = Port::open(info)?;
            let q = |cmd: u8, at| {
                let msg = [6, 0, 2, 0, 0x9A, 0, 0, 0x68, 0x4A, 0x8E, 0x0A, 0, 0, 0, 0xBB, cmd];
                ask(&port, &msg, &[(0, 0x0B), (2, 0xBB), (3, cmd)], at)
            };
            let level = q(2, 7);
            Some(("Cloud II Wireless", level.and_then(|l| percent(l, q(3, 4) == Some(1)))))
        }
        (HP, 0x02CC) if info.page == 0x01C0 => {
            let port = Port::open(info)?;
            let q = |op: u8| ask(&port, &[0x0C, 2, 3, 1, 0, op], &[(0, 0x0C), (5, op)], 6);
            let on = q(0x02) == Some(2);
            let level = if on { q(0x06) } else { None };
            Some(("Cloud III S Wireless", level.and_then(|l| percent(l, q(0x48) == Some(1)))))
        }
        (HP, 0x098D) if info.is_vendor_page() => {
            let port = Port::open(info)?;
            let q = |cmd: u8| ask(&port, &[0x21, 0xBB, cmd], &[(0, 0x21), (1, 0xBB), (2, cmd)], 3);
            let on = q(0x03).is_some_and(|v| v != 1);
            *charging = on && q(0x0C) == Some(1);
            let level = if on && !*charging { q(0x0B) } else { None };
            Some(("Cloud Alpha Wireless", level.and_then(|l| percent(l, false))))
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn is(r: Reply) -> Parsed {
        match r {
            Is(v) => v,
            Other => panic!("not taken as an answer"),
        }
    }

    #[test]
    fn steelseries() {
        assert_eq!(is(nova_7(0x2202, &[0xB0, 0, 3, 3])), Some((75, false)));
        assert_eq!(is(nova_7(0x22A1, &[0xB0, 0, 83, 1])), Some((83, true)));
        assert_eq!(is(nova_7(0x22A1, &[0xB0, 0, 83, 0])), None);
        assert_eq!(is(nova_5(0, &[0xB0, 3, 0, 61, 0])), Some((61, false)));
        assert_eq!(is(steel_mouse(0, &[0xD2, 0x80 | 11])), Some((50, true)));
        assert_eq!(is(arctis_9(0, &[0, 0, 0, 0x9A, 1])), Some((100, true)));
        assert!(matches!(nova_7(0x2202, &[0x45, 0, 3, 3]), Other));
    }

    #[test]
    fn corsair_mic_bit() {
        assert_eq!(is(corsair_void(0, &[0x64, 0, 0x80 | 40, 0xB1, 1])), Some((40, false)));
        assert_eq!(is(corsair_void(0, &[0x64, 0, 40, 0xB1, 0])), None);
    }
}
