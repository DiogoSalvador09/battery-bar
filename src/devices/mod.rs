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
    /// Charging, and it does not say how full it is.
    Unknown,
}

impl Charge {
    pub fn text(self) -> String {
        match self {
            Charge::Percent(p) => format!("{p}%"),
            Charge::Step(s) => ["Empty", "Low", "Mid", "Full"][s.min(3) as usize].to_string(),
            Charge::Unknown => String::new(),
        }
    }

    fn fraction(self) -> f32 {
        match self {
            Charge::Percent(p) => p as f32 / 100.0,
            Charge::Step(s) => [0.05, 0.25, 0.6, 1.0][s.min(3) as usize],
            Charge::Unknown => 0.0,
        }
    }

    /// Whether it is at or under `percent`. Steps are low from "Low" down.
    pub fn is_low(self, percent: u8) -> bool {
        match self {
            Charge::Percent(p) => p <= percent,
            Charge::Step(s) => s <= 1,
            Charge::Unknown => false,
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
    pub charging: Vec<Device>,
}

const VENDORS: &[u16] = &[
    logitech::VENDOR, playstation::VENDOR, razer::VENDOR,
    headsets::STEELSERIES, headsets::HP, headsets::KINGSTON, headsets::CORSAIR,
];

#[derive(Default)]
pub struct Hub {
    logitech: logitech::Logitech,
    bluetooth: bluetooth::Bluetooth,
    xinput: Option<xbox::XInput>,
    /// Last reading of each device and when it was taken.
    last: Vec<(Device, Instant)>,
    usb: Vec<Device>,
}

impl Hub {
    /// Look for new devices behind every receiver on the next `read`.
    pub fn rescan(&mut self) {
        self.logitech.rescan();
        self.bluetooth.rescan();
    }

    /// Asks every device. Takes a moment, so call it off the UI thread.
    pub fn read(&mut self) -> Vec<Device> {
        let (all, xinput) = hid::list(VENDORS);
        if xinput != self.xinput.is_some() {
            self.xinput = if xinput { xbox::XInput::load() } else { None };
        }
        let mut s = Scan::default();
        self.logitech.scan(&all, &mut s);
        playstation::scan(&all, &mut s);
        razer::scan(&all, &mut s);
        headsets::scan(&all, &mut s);
        corsair::scan(&all, &mut s);
        self.remember(&mut s);
        self.usb = s.found;
        self.bluetooth.rescan();
        self.quick()
    }

    /// Only what Windows already knows (Bluetooth, Xbox), plus the last answers of the rest.
    pub fn quick(&mut self) -> Vec<Device> {
        let mut s = Scan { found: self.usb.clone(), ..Default::default() };
        self.bluetooth.scan(&mut s);
        if let Some(x) = &self.xinput {
            x.scan(&mut s);
        }
        merge(s.found)
    }

    fn remember(&mut self, s: &mut Scan) {
        let now = Instant::now();
        let last = |id: &str| self.last.iter().find(|(d, _)| d.id == id);
        for id in &s.silent {
            // Quiet over its receiver because it is on its cable.
            if s.found.iter().chain(&s.charging).any(|d| d.id == *id) {
                continue;
            }
            // Whether it still charges is not known, and without a level there is nothing to show.
            if let Some((d, at)) = last(id).filter(|(d, _)| d.charge != Charge::Unknown) {
                s.found.push(Device { asleep: Some(*at), charging: false, ..d.clone() });
            }
        }
        for d in s.charging.drain(..) {
            let charge = last(&d.id).map_or(d.charge, |(l, _)| l.charge);
            s.found.push(Device { charge, ..d });
        }
        self.last.retain(|(l, _)| s.found.iter().any(|d| d.id == l.id && d.asleep.is_some()));
        self.last.extend(s.found.iter().filter(|d| d.asleep.is_none()).map(|d| (d.clone(), now)));
    }
}

/// A controller on Bluetooth can also be one of the XInput pads, which does not say so. Each takes
/// away the one pad closest to its level, if they are close at all.
fn join_xbox(all: &mut Vec<Device>) {
    let levels: Vec<f32> = all
        .iter()
        .filter(|d| d.id.starts_with("bluetooth:") && d.kind == Kind::Controller && d.name.to_lowercase().contains("xbox"))
        .map(|d| d.charge.fraction())
        .collect();
    for level in levels {
        let pads = all.iter().enumerate().filter(|(_, d)| d.id.starts_with("xbox:"));
        let closest = pads.map(|(i, d)| (i, (d.charge.fraction() - level).abs())).min_by(|a, b| a.1.total_cmp(&b.1));
        if let Some((i, _)) = closest.filter(|(_, away)| *away < 0.3) {
            all.remove(i);
        }
    }
}

fn source(d: &Device) -> &str {
    d.id.split(':').next().unwrap_or("")
}

/// Whether two entries are the same device.
fn twins(a: &Device, b: &Device) -> bool {
    if a.id == b.id && source(a) == "logitech" {
        return true;
    }
    let (x, y) = (a.name.to_lowercase(), b.name.to_lowercase());
    if source(a) == source(b) {
        // Two targets of one Corsair receiver are two devices, whatever their names.
        let receiver = |d: &Device| d.id.rsplit_once(':').map(|(r, _)| r.to_string());
        let neighbours = source(a) == "corsair" && a.id != b.id && receiver(a) == receiver(b);
        return x == y && a.kind != Kind::Controller && !neighbours;
    }
    // Windows often does not know what a Bluetooth device is.
    let kinds = a.kind == b.kind && a.kind != Kind::Controller || (a.kind == Kind::Other) != (b.kind == Kind::Other);
    kinds && (x.contains(&y) || y.contains(&x))
}

/// One entry per device. The same one can be seen twice: over its receiver and its charging
/// cable, or by its maker's protocol and by Windows. Two equal controllers are both kept.
fn merge(mut all: Vec<Device>) -> Vec<Device> {
    join_xbox(&mut all);
    // Razer's dongle for any mouse has no name of its own, and stops answering when the mouse
    // is on its cable.
    if all.iter().any(|d| source(d) == "razer" && d.kind == Kind::Mouse && d.asleep.is_none() && d.charging) {
        all.retain(|d| d.id != "razer:00b3" || d.asleep.is_none());
    }
    let mut out: Vec<Device> = Vec::new();
    for mut d in all {
        let Some(o) = out.iter_mut().find(|o| twins(o, &d)) else {
            out.push(d);
            continue;
        };
        if d.asleep.is_none() && (o.asleep.is_some() || (d.charging && !o.charging)) {
            if d.kind == Kind::Other {
                (d.kind, d.name) = (o.kind, std::mem::take(&mut o.name));
            }
            if d.charge == Charge::Unknown {
                d.charge = o.charge;
            }
            *o = d;
        } else if o.charge == Charge::Unknown {
            o.charge = d.charge;
        }
    }
    let order = [Kind::Headset, Kind::Mouse, Kind::Keyboard, Kind::Controller, Kind::Phone, Kind::Pen, Kind::Other];
    let place = |d: &Device| order.iter().position(|k| *k == d.kind);
    out.sort_by(|a, b| place(a).cmp(&place(b)).then_with(|| a.name.cmp(&b.name)).then_with(|| a.id.cmp(&b.id)));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dev(id: &str, name: &str, kind: Kind, p: u8, charging: bool) -> Device {
        Device { id: id.into(), name: name.into(), kind, charge: Charge::Percent(p), charging, asleep: None }
    }

    fn asleep(d: Device) -> Device {
        Device { asleep: Some(Instant::now()), ..d }
    }

    /// A mouse on its cable, with the receiver still there: once asleep, once still answering.
    #[test]
    fn one_entry_while_charging() {
        let mouse = |charging, kind, name: &str| dev("logitech:0000abcd", name, kind, 54, charging);
        let out = merge(vec![mouse(false, Kind::Mouse, "Logitech PRO"), mouse(true, Kind::Mouse, "Logitech PRO")]);
        assert!(out.len() == 1 && out[0].charging);
        let mut hub = Hub::default();
        for _ in 0..3 {
            let mut s = Scan { found: vec![mouse(true, Kind::Mouse, "Logitech PRO")], silent: vec!["logitech:0000abcd".into()], ..Default::default() };
            hub.remember(&mut s);
            assert!(s.found.len() == 1 && hub.last.len() == 1);
        }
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
    fn windows_does_not_know_the_kind() {
        let maker = dev("logitech:a", "Logitech M720 Triathlon Multi-Device Mouse", Kind::Mouse, 70, false);
        let windows = dev("bluetooth:b", "M720 Triathlon", Kind::Other, 60, false);
        let m = merge(vec![maker.clone(), windows.clone()]);
        assert_eq!(m, vec![maker.clone()]);
        // Asleep on its receiver, awake on Bluetooth.
        let m = merge(vec![asleep(maker.clone()), windows]);
        assert_eq!((m.len(), m[0].kind, &m[0].name, m[0].charge, m[0].asleep), (1, Kind::Mouse, &maker.name, Charge::Percent(60), None));
    }

    #[test]
    fn asleep_never_replaces_awake() {
        let m = merge(vec![dev("razer:1", "Razer Viper", Kind::Mouse, 50, false), asleep(dev("razer:2", "Razer Viper", Kind::Mouse, 12, true))]);
        assert_eq!((m.len(), m[0].charge, m[0].asleep), (1, Charge::Percent(50), None));
    }

    #[test]
    fn unknown_level_takes_the_other_one() {
        let silent = Device { charge: Charge::Unknown, ..dev("logitech:a", "Logitech MX Keys", Kind::Keyboard, 0, true) };
        let m = merge(vec![silent, dev("bluetooth:b", "MX Keys", Kind::Keyboard, 40, false)]);
        assert_eq!((m.len(), m[0].charge, m[0].charging), (1, Charge::Percent(40), true));
    }

    #[test]
    fn xbox_on_bluetooth_and_adapter() {
        let bt = |p| dev("bluetooth:x", "Xbox Wireless Controller", Kind::Controller, p, false);
        let pad = |n, s| Device { charge: Charge::Step(s), ..dev(&format!("xbox:{n}"), "Xbox controller", Kind::Controller, 0, false) };
        let ids = |all| merge(all).into_iter().map(|d| d.id).collect::<Vec<_>>();
        assert_eq!(ids(vec![bt(70), pad(0, 3), pad(1, 1), pad(2, 2)]), ["bluetooth:x", "xbox:0", "xbox:1"]);
        // Too far apart to be the same one.
        assert_eq!(ids(vec![bt(70), pad(0, 1)]), ["bluetooth:x", "xbox:0"]);
        assert_eq!(ids(vec![bt(70), bt(100), pad(0, 3), pad(1, 2)]).len(), 2);
    }

    #[test]
    fn two_devices_on_one_corsair_receiver() {
        let k57 = |id: &str, p| dev(id, "Corsair K57 RGB Wireless", Kind::Keyboard, p, false);
        assert_eq!(merge(vec![k57("corsair:1ba6:9", 70), k57("corsair:1ba6:10", 10)]).len(), 2);
        assert_eq!(merge(vec![k57("corsair:1ba6:9", 70), k57("corsair:1b62:9", 70)]).len(), 1);
    }

    #[test]
    fn razer_dongle_while_on_the_cable() {
        let dongle = asleep(dev("razer:00b3", "Razer mouse", Kind::Mouse, 40, false));
        let mouse = |charging| dev("razer:00c0", "Razer Viper V3 Pro", Kind::Mouse, 41, charging);
        assert_eq!(merge(vec![dongle.clone(), mouse(true)]).len(), 1);
        assert_eq!(merge(vec![dongle, mouse(false)]).len(), 2);
    }

    #[test]
    fn low() {
        assert!(Charge::Percent(20).is_low(20) && !Charge::Percent(21).is_low(20));
        assert!(Charge::Step(1).is_low(5) && !Charge::Step(2).is_low(100) && !Charge::Unknown.is_low(100));
        assert_eq!(Charge::Unknown.text(), "");
    }

    #[test]
    fn charging_without_a_level() {
        let charging = || Scan { charging: vec![Device { charge: Charge::Unknown, ..dev("a", "M", Kind::Mouse, 0, true) }], ..Default::default() };
        let silent = || Scan { silent: vec!["a".into()], ..Default::default() };
        let mut hub = Hub::default();
        let mut s = charging();
        hub.remember(&mut s);
        assert_eq!((s.found.len(), s.found[0].charge, s.found[0].charging), (1, Charge::Unknown, true));
        let mut s = silent();
        hub.remember(&mut s);
        assert!(s.found.is_empty() && hub.last.is_empty());
        // With an earlier level, that one stays, also when it then goes silent.
        hub.remember(&mut Scan { found: vec![dev("a", "M", Kind::Mouse, 12, false)], ..Default::default() });
        let mut s = charging();
        hub.remember(&mut s);
        assert_eq!((s.found[0].charge, s.found[0].charging), (Charge::Percent(12), true));
        let mut s = silent();
        hub.remember(&mut s);
        assert_eq!((s.found[0].charge, s.found[0].charging, s.found[0].asleep.is_some()), (Charge::Percent(12), false, true));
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
