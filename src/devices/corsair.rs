//! Newer Corsair devices (SLIPSTREAM receivers, Virtuoso, HS80, VOID v2): the "Bragi" protocol.

use super::hid::{HidInfo, Port};
use super::headsets::CORSAIR;
use super::{Charge, Device, Kind, Scan};

const GET: u8 = 0x02;
const LEVEL: u8 = 0x0F;
const STATUS: u8 = 0x10;
const PRODUCT: u8 = 0x12;

struct Model {
    pid: u16,
    name: &'static str,
    kind: Kind,
    /// Who to ask: 8 is the USB device itself, 9 and up are devices behind a receiver.
    targets: &'static [u8],
}

const MODELS: &[Model] = &[
    Model { pid: 0x0A64, name: "Virtuoso XT", kind: Kind::Headset, targets: &[9] },
    Model { pid: 0x0A62, name: "Virtuoso XT", kind: Kind::Headset, targets: &[8] },
    Model { pid: 0x0A3E, name: "Virtuoso SE", kind: Kind::Headset, targets: &[9] },
    Model { pid: 0x0A3D, name: "Virtuoso SE", kind: Kind::Headset, targets: &[9] },
    Model { pid: 0x2A08, name: "VOID Wireless v2", kind: Kind::Headset, targets: &[9] },
    Model { pid: 0x2A02, name: "Virtuoso MAX", kind: Kind::Headset, targets: &[9] },
    Model { pid: 0x0A97, name: "HS80 MAX", kind: Kind::Headset, targets: &[9] },
    Model { pid: 0x1B62, name: "K57 RGB Wireless", kind: Kind::Keyboard, targets: &[9] },
    Model { pid: 0x1B66, name: "Ironclaw RGB Wireless", kind: Kind::Mouse, targets: &[9] },
    Model { pid: 0x1B65, name: "Harpoon RGB Wireless", kind: Kind::Mouse, targets: &[9] },
    Model { pid: 0x1B81, name: "Dark Core RGB Pro", kind: Kind::Mouse, targets: &[9] },
    Model { pid: 0x1B7F, name: "Dark Core RGB Pro SE", kind: Kind::Mouse, targets: &[9] },
    // One receiver for up to three devices.
    Model { pid: 0x1BA6, name: "", kind: Kind::Other, targets: &[9, 10, 11] },
];

/// The value in an answer to "get `property`". `r` starts at the byte after the report id.
fn parse(target: u8, r: &[u8]) -> Option<Option<u32>> {
    match r {
        [from, GET, status, a, b, c, ..] if *from == target - 8 => {
            Some((*status == 0).then(|| u32::from_le_bytes([*a, *b, *c, 0])))
        }
        _ => None,
    }
}

fn get(port: &Port, numbered: bool, target: u8, property: u8) -> Option<u32> {
    // With report ids the question is 02 target get property. Without, some models want that 02 as
    // well (headsets) and the rest do not (mice, keyboards), so the caller picks through `numbered`.
    let msg: &[u8] = if numbered { &[2, target, GET, property] } else { &[0, target, GET, property] };
    if !port.write(msg) {
        return None;
    }
    port.wait_for(300, |r| parse(target, r.get(1..)?))?
}

/// VOID v2, HS80 MAX and Virtuoso MAX: the 02 is part of the message and answers sit one byte later.
fn get_headset(port: &Port, target: u8, property: u8) -> Option<u32> {
    if port.write(&[0, 2, target, GET, property]) {
        return port.wait_for(300, |r| parse(target, r.get(2..)?))?;
    }
    // In case Windows treats that 02 as a report id.
    get(port, true, target, property)
}

/// Name and kind of a device behind the shared receiver.
fn product(id: Option<u32>, target: u8) -> (String, Kind) {
    match id {
        Some(0x1B6E) => ("K57 RGB Wireless".into(), Kind::Keyboard),
        _ => (format!("wireless device {}", target - 8), Kind::Other),
    }
}

pub fn scan(all: &[HidInfo], out: &mut Scan) {
    for info in all.iter().filter(|i| i.vid == CORSAIR && i.is_vendor_page() && i.output_len > 5 && i.input_len > 6) {
        let Some(m) = MODELS.iter().find(|m| m.pid == info.pid) else { continue };
        let virtuoso = matches!(m.pid, 0x0A3D | 0x0A3E | 0x0A62 | 0x0A64);
        if virtuoso && info.page != 0xFF42 {
            continue;
        }
        // Answers do not say what they answer, and Corsair's own software may be asking too. So a
        // level only counts when it comes back twice.
        let late = matches!(m.pid, 0x2A08 | 0x2A02 | 0x0A97);
        if late && info.interface != Some(4) {
            continue;
        }
        let Some(port) = Port::open(info) else { continue };
        for &target in m.targets {
            let ask = |property| if late { get_headset(&port, target, property) } else { get(&port, virtuoso, target, property) };
            // Tenths of a percent.
            let mut last = None;
            let mut level = None;
            for _ in 0..4 {
                match ask(LEVEL) {
                    None => break, // nobody there
                    Some(v @ 10..=1000) if last == Some(v) => {
                        level = Some(v);
                        break;
                    }
                    other => last = other,
                }
            }
            let Some(level) = level else { continue };
            let id = format!("corsair:{:04x}:{target}", info.pid);
            if out.found.iter().any(|d| d.id == id) {
                continue;
            }
            let (mut name, mut kind) = (m.name.to_string(), m.kind);
            if name.is_empty() {
                (name, kind) = product(ask(PRODUCT), target);
            }
            out.found.push(Device {
                id, name: format!("Corsair {name}"), kind, charge: Charge::Percent((level / 10) as u8),
                charging: ask(STATUS) == Some(1) && ask(STATUS) == Some(1), asleep: None,
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn answers() {
        assert_eq!(parse(9, &[1, 2, 0, 0x2A, 0x03, 0, 0]), Some(Some(810)));
        assert_eq!(parse(9, &[1, 2, 5, 0, 0, 0, 0]), Some(None));
        assert_eq!(parse(9, &[0, 2, 0, 1, 1, 0, 0]), None);
    }

    #[test]
    fn products() {
        assert_eq!(product(Some(0x1B6E), 9), ("K57 RGB Wireless".into(), Kind::Keyboard));
        assert_eq!(product(Some(0x1234), 10), ("wireless device 2".into(), Kind::Other));
        assert_eq!(product(None, 11), ("wireless device 3".into(), Kind::Other));
    }
}
