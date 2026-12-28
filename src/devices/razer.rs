//! Razer mice and keyboards, through the 90-byte feature report their own software uses.

use super::hid::{HidInfo, Port};
use super::razer_models::MODELS;
use super::{Charge, Device, Scan};
use std::time::Duration;

pub const VENDOR: u16 = 0x1532;
const BATTERY: u8 = 0x80;
const CHARGING: u8 = 0x84;

/// A read-only "power" question (class 7), with the report id in front.
pub fn request(transaction: u8, command: u8) -> [u8; 91] {
    let mut m = [0u8; 91];
    m[2] = transaction;
    m[6] = 2; // data size
    m[7] = 7; // power
    m[8] = command;
    m[89] = m[3..89].iter().fold(0, |a, b| a ^ b);
    m
}

fn ask(port: &Port, transaction: u8, command: u8) -> Option<u8> {
    // Small mice on batteries take up to half a second.
    for _ in 0..2 {
        if !port.set_feature(&request(transaction, command)) {
            return None;
        }
        for _ in 0..9 {
            std::thread::sleep(Duration::from_millis(60));
            let r = port.get_feature(0)?;
            if r.len() < 91 || r[7] != 7 || r[8] != command {
                continue;
            }
            match r[1] {
                0 | 1 => continue, // not answered yet
                2 => return Some(r[10]),
                3 | 4 => break, // failed or no link: ask once more
                _ => return None,
            }
        }
    }
    None
}

pub fn scan(all: &[HidInfo], out: &mut Scan) {
    let mut done: Vec<u16> = Vec::new();
    for info in all.iter().filter(|i| i.vid == VENDOR && i.feature_len == 91) {
        let Some(&(pid, transaction, kind, name)) = MODELS.iter().find(|m| m.0 == info.pid) else { continue };
        if done.contains(&pid) {
            continue;
        }
        let Some(port) = Port::open_features(info) else { continue };
        let id = format!("razer:{pid:04x}");
        match ask(&port, transaction, BATTERY) {
            Some(raw) if raw > 0 => {
                done.push(pid);
                out.silent.retain(|s| *s != id);
                out.found.push(Device {
                    id, name: format!("Razer {name}"), kind,
                    charge: Charge::Percent((raw as f32 / 2.55).round() as u8),
                    charging: ask(&port, transaction, CHARGING) == Some(1), asleep: None,
                });
            }
            _ if !out.silent.contains(&id) => out.silent.push(id),
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn request_checksum() {
        let m = request(0x1F, BATTERY);
        assert_eq!((m[2], m[6], m[7], m[8], m[89]), (0x1F, 2, 7, 0x80, 2 ^ 7 ^ 0x80));
    }

    #[test]
    fn no_model_twice() {
        for (i, a) in MODELS.iter().enumerate() {
            assert!(MODELS[i + 1..].iter().all(|b| a.0 != b.0), "{:04x}", a.0);
        }
    }
}
