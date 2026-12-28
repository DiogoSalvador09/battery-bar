//! Finds wireless devices and reads their batteries. Each brand is one file with a `scan`.

pub mod bluetooth;
mod corsair;
mod headsets;
mod hid;
mod logitech;
pub mod playstation;
mod razer;
mod razer_models;
mod xbox;

use std::collections::HashMap;
use std::time::Instant;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Kind {
    Mouse,
    Keyboard,
    Headset,
    Controller,
    Phone,
    Pen,
    Other,
}

impl Kind {
    pub fn word(self) -> &'static str {
        match self {
            Kind::Mouse => "mouse",
            Kind::Keyboard => "keyboard",
            Kind::Headset => "headset",
            Kind::Controller => "controller",
            Kind::Phone => "phone",
            Kind::Pen => "pen",
            Kind::Other => "device",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Charge {
    Percent(u8),
    /// 0 empty, 1 low, 2 medium, 3 full: all that Xbox controllers tell.
    Step(u8),
}

impl Charge {
    pub fn text(self) -> String {
        match self {
            Charge::Percent(p) => format!("{p}%"),
            Charge::Step(s) => ["Empty", "Low", "Mid", "Full"][s.min(3) as usize].to_string(),
        }
    }

    pub fn fraction(self) -> f32 {
        match self {
            Charge::Percent(p) => p as f32 / 100.0,
            Charge::Step(s) => [0.05, 0.25, 0.6, 1.0][s.min(3) as usize],
        }
    }

    pub fn is_low(self) -> bool {
        match self {
            Charge::Percent(p) => p <= 15,
            Charge::Step(s) => s <= 1,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Device {
    pub id: String,
    pub name: String,
    pub kind: Kind,
    pub charge: Charge,
    pub charging: bool,
    /// Set when it stopped answering: when the reading was taken.
    pub asleep: Option<Instant>,
}

/// What one round of questions found.
#[derive(Default)]
pub struct Scan {
    pub found: Vec<Device>,
    /// Known to be there but not answering: a mouse that went to sleep.
    pub silent: Vec<String>,
    /// Charging, but not saying how full it is.
    pub charging: Vec<String>,
}

const VENDORS: &[u16] = &[
    logitech::VENDOR, playstation::VENDOR, razer::VENDOR,
    headsets::STEELSERIES, headsets::HP, headsets::KINGSTON, headsets::CORSAIR,
];

#[derive(Default)]
pub struct Hub {
    logitech: logitech::Logitech,
    /// Last reading of each device and when it was taken.
    last: HashMap<String, (Device, Instant)>,
    usb: Scan,
}

impl Hub {
    /// Look for new devices behind every receiver on the next `read`.
    pub fn rescan(&mut self) {
        self.logitech.rescan();
    }

    /// Asks every device. Takes a moment, so call it off the UI thread.
    pub fn read(&mut self) -> Vec<Device> {
        let all = hid::list(VENDORS);
        let mut s = Scan::default();
        self.logitech.scan(&all, &mut s);
        playstation::scan(&all, &mut s);
        razer::scan(&all, &mut s);
        headsets::scan(&all, &mut s);
        corsair::scan(&all, &mut s);
        self.remember(&mut s);
        self.usb = s;
        self.quick()
    }

    /// Only what Windows already knows (Bluetooth, Xbox), plus the last answers of the rest.
    pub fn quick(&self) -> Vec<Device> {
        let mut direct = self.usb.found.clone();
        let mut windows = Scan::default();
        bluetooth::scan(&mut windows);
        xbox::scan(&mut windows);
        direct.append(&mut windows.found);
        merge(direct)
    }

    fn remember(&mut self, s: &mut Scan) {
        let now = Instant::now();
        for id in &s.silent {
            if let Some((d, at)) = self.last.get(id) {
                s.found.push(Device { asleep: Some(*at), ..d.clone() });
            }
        }
        for id in &s.charging {
            if let Some((d, _)) = self.last.get(id) {
                s.found.push(Device { charging: true, ..d.clone() });
            }
        }
        self.last.retain(|id, _| s.found.iter().any(|d| d.id == *id));
        for d in s.found.iter().filter(|d| d.asleep.is_none()) {
            self.last.insert(d.id.clone(), (d.clone(), now));
        }
    }
}

/// One entry per device. The same one can be seen twice: over its receiver and its charging
/// cable, or by its maker's protocol and by Windows. Two equal controllers are both kept.
fn merge(all: Vec<Device>) -> Vec<Device> {
    let source = |d: &Device| d.id.split(':').next().unwrap_or("").to_string();
    let mut out: Vec<Device> = Vec::new();
    for d in all {
        let twin = out.iter().position(|o| {
            let (a, b) = (o.name.to_lowercase(), d.name.to_lowercase());
            if source(o) == source(&d) {
                a == b && d.kind != Kind::Controller
            } else if d.kind == Kind::Controller && o.kind == Kind::Controller {
                a.contains("xbox") && b.contains("xbox")
            } else {
                o.kind == d.kind && (a.contains(&b) || b.contains(&a))
            }
        });
        match twin {
            Some(i) => {
                let o = &out[i];
                if (o.asleep.is_some() && d.asleep.is_none()) || (d.charging && !o.charging) {
                    out[i] = d;
                }
            }
            None => out.push(d),
        }
    }
    let order = [Kind::Headset, Kind::Mouse, Kind::Keyboard, Kind::Controller, Kind::Phone, Kind::Pen, Kind::Other];
    out.sort_by_key(|d| (order.iter().position(|k| *k == d.kind), d.name.clone(), d.id.clone()));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dev(id: &str, name: &str, kind: Kind, p: u8, charging: bool) -> Device {
        Device { id: id.into(), name: name.into(), kind, charge: Charge::Percent(p), charging, asleep: None }
    }

    #[test]
    fn same_mouse_on_receiver_and_cable() {
        let m = merge(vec![dev("razer:1", "Razer Viper", Kind::Mouse, 50, false), dev("razer:2", "Razer Viper", Kind::Mouse, 51, true)]);
        assert_eq!((m.len(), m[0].charging), (1, true));
    }

    #[test]
    fn seen_by_maker_and_windows() {
        let m = merge(vec![dev("logitech:a", "Logitech MX Master 3S", Kind::Mouse, 70, false), dev("bluetooth:b", "MX Master 3S", Kind::Mouse, 70, false)]);
        assert_eq!((m.len(), m[0].id.as_str()), (1, "logitech:a"));
    }

    #[test]
    fn two_equal_controllers_stay() {
        let m = merge(vec![dev("sony:a", "DualSense controller", Kind::Controller, 70, false), dev("sony:b", "DualSense controller", Kind::Controller, 40, false)]);
        assert_eq!(m.len(), 2);
    }

    #[test]
    fn sleeping_mouse_is_kept_until_unplugged() {
        let mut hub = Hub::default();
        hub.remember(&mut Scan { found: vec![dev("a", "M", Kind::Mouse, 54, false)], silent: vec![], charging: vec![] });
        let mut s = Scan { found: vec![], silent: vec!["a".into()], charging: vec![] };
        hub.remember(&mut s);
        assert!(s.found[0].asleep.is_some());
        let mut s = Scan { found: vec![], silent: vec!["a".into()], charging: vec![] };
        hub.remember(&mut s);
        assert_eq!(s.found.len(), 1);
        let mut s = Scan::default();
        hub.remember(&mut s);
        assert!(s.found.is_empty() && hub.last.is_empty());
    }
}
