//! What the user chose, kept as `name=value` lines in one small text file.

use crate::devices::{Device, Kind};
use std::collections::BTreeMap;
use std::io::Write;
use std::path::Path;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Place {
    #[default]
    Taskbar,
    /// One icon per device in the notification area, usually behind the arrow.
    Tray,
    Hidden,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Show {
    #[default]
    Both,
    Icon,
    Number,
}

/// Every picture a device can have, in the order the settings window steps through them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Icon {
    Mouse,
    Headset,
    Headphones,
    Earbuds,
    DualSense,
    Xbox,
    Keyboard,
    Phone,
    Pen,
    Battery,
}

impl Icon {
    pub const ALL: [Icon; 10] = [
        Icon::Mouse, Icon::Headset, Icon::Headphones, Icon::Earbuds, Icon::DualSense, Icon::Xbox, Icon::Keyboard, Icon::Phone, Icon::Pen, Icon::Battery,
    ];

    pub fn word(self) -> &'static str {
        ["mouse", "headset", "headphones", "earbuds", "dualsense", "xbox", "keyboard", "phone", "pen", "battery"][self as usize]
    }

    fn from_word(s: &str) -> Option<Icon> {
        Icon::ALL.into_iter().find(|i| i.word() == s)
    }

    /// The picture for a device the user has not chosen one for.
    pub fn of(id: &str, name: &str, kind: Kind) -> Icon {
        let name = name.to_lowercase();
        let has = |words: &[&str]| words.iter().any(|w| name.contains(w));
        match kind {
            Kind::Mouse => Icon::Mouse,
            Kind::Keyboard => Icon::Keyboard,
            Kind::Headset if !id.starts_with("bluetooth:") => Icon::Headset,
            Kind::Headset if has(&["buds", "airpods", "wf-", "earphone"]) => Icon::Earbuds,
            Kind::Headset => Icon::Headphones,
            Kind::Controller if id.starts_with("sony:") || has(&["dualsense", "dualshock"]) => Icon::DualSense,
            Kind::Controller => Icon::Xbox,
            Kind::Phone => Icon::Phone,
            Kind::Pen => Icon::Pen,
            Kind::Other => Icon::Battery,
        }
    }
}

/// Sizes in percent and spacings in pixels that can be picked.
pub const SIZES: [(u8, &str); 3] = [(85, "Small"), (100, "Normal"), (120, "Large")];
pub const GAPS: [(u8, &str); 3] = [(3, "Tight"), (7, "Normal"), (12, "Wide")];
/// Colours to pick from; `None` follows the taskbar.
pub const COLOURS: [(Option<u32>, &str); 9] = [
    (None, "Automatic"), (Some(0xFFFFFF), "White"), (Some(0x1A1A1A), "Black"), (Some(0xFF8A80), "Red"), (Some(0xFFB868), "Orange"),
    (Some(0xFFE27A), "Yellow"), (Some(0x8CE99A), "Green"), (Some(0x7CC0FF), "Blue"), (Some(0xD0A8FF), "Purple"),
];
pub const LOW: std::ops::RangeInclusive<u8> = 5..=30;

#[derive(Clone, Debug, PartialEq)]
pub struct Settings {
    pub place: Place,
    /// Where to go back to when the app is opened while hidden.
    pub before_hiding: Place,
    pub show: Show,
    pub size: u8,
    pub gap: u8,
    pub colour: Option<u32>,
    /// Red at this percentage and below, in steps of 5.
    pub low: u8,
    pub notify: bool,
    pub names_on_hover: bool,
    pub playstation_bluetooth: bool,
    /// Devices not to show, and chosen icons, by device id. The name is kept for the settings window.
    pub hidden: BTreeMap<String, String>,
    pub icons: BTreeMap<String, Icon>,
}

impl Default for Settings {
    fn default() -> Settings {
        Settings {
            place: Place::Taskbar, before_hiding: Place::Taskbar, show: Show::Both, size: 100, gap: 7, colour: None, low: 15, notify: false,
            names_on_hover: false, playstation_bluetooth: false, hidden: BTreeMap::new(), icons: BTreeMap::new(),
        }
    }
}

const FILE: &str = "settings.txt";

fn place(s: &str) -> Option<Place> {
    Some(match s {
        "taskbar" => Place::Taskbar,
        "tray" => Place::Tray,
        "hidden" => Place::Hidden,
        _ => return None,
    })
}

fn place_word(p: Place) -> &'static str {
    match p {
        Place::Taskbar => "taskbar",
        Place::Tray => "tray",
        Place::Hidden => "hidden",
    }
}

impl Settings {
    /// Reads the file. Lines that make no sense are skipped, so a damaged file never stops the app.
    pub fn parse(text: &str) -> Settings {
        let mut s = Settings::default();
        // Some editors put an invisible mark in front, which would hide the first line.
        for (key, v) in text.trim_start_matches('\u{FEFF}').lines().filter_map(|l| l.split_once('=')) {
            let v = v.trim_end();
            match key {
                "place" => s.place = place(v).unwrap_or_default(),
                "before_hiding" => s.before_hiding = place(v).filter(|p| *p != Place::Hidden).unwrap_or_default(),
                "show" => s.show = match v { "icon" => Show::Icon, "number" => Show::Number, _ => Show::Both },
                "size" => s.size = v.parse().ok().filter(|n| SIZES.iter().any(|o| o.0 == *n)).unwrap_or(s.size),
                "gap" => s.gap = v.parse().ok().filter(|n| GAPS.iter().any(|o| o.0 == *n)).unwrap_or(s.gap),
                "colour" => s.colour = u32::from_str_radix(v, 16).ok().map(|c| c & 0xFF_FFFF),
                "low" => s.low = v.parse().ok().filter(|n| LOW.contains(n)).unwrap_or(s.low),
                "notify" => s.notify = v == "on",
                "names_on_hover" => s.names_on_hover = v == "on",
                "playstation_bluetooth" => s.playstation_bluetooth = v == "on",
                "hide" => if let Some((id, name)) = v.split_once('\t') { s.hidden.insert(id.into(), name.into()); },
                "icon" => if let Some((id, icon)) = v.split_once('\t').and_then(|(id, w)| Some((id, Icon::from_word(w)?))) { s.icons.insert(id.into(), icon); },
                _ => {}
            }
        }
        s
    }

    pub fn text(&self) -> String {
        let on = |b| if b { "on" } else { "off" };
        let show = match self.show { Show::Both => "both", Show::Icon => "icon", Show::Number => "number" };
        let mut t = format!(
            "place={}\nbefore_hiding={}\nshow={show}\nsize={}\ngap={}\nlow={}\nnotify={}\nnames_on_hover={}\nplaystation_bluetooth={}\n",
            place_word(self.place), place_word(self.before_hiding), self.size, self.gap, self.low, on(self.notify), on(self.names_on_hover),
            on(self.playstation_bluetooth),
        );
        if let Some(c) = self.colour {
            t += &format!("colour={c:06x}\n");
        }
        // Names come from the devices themselves, so keep them on their line.
        let clean = |s: &str| s.replace(['\n', '\r', '\t'], " ");
        for (id, name) in &self.hidden {
            t += &format!("hide={}\t{}\n", clean(id), clean(name));
        }
        for (id, icon) in &self.icons {
            t += &format!("icon={}\t{}\n", clean(id), icon.word());
        }
        t
    }

    /// Reads the settings, taking over the two files version 1.0 used.
    pub fn load(dir: &Path) -> Settings {
        let file = dir.join(FILE);
        for _ in 0..20 {
            match std::fs::read(&file) {
                Ok(t) => return Settings::parse(&String::from_utf8_lossy(&t)),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => break,
                // Something else has it open for a moment; giving up would lose every choice.
                Err(_) => std::thread::sleep(std::time::Duration::from_millis(100)),
            }
        }
        let mut s = Settings::default();
        s.playstation_bluetooth = dir.join("playstation-bluetooth").exists();
        s
    }

    /// Writes to a second file first, so a crash or power cut cannot leave half a file.
    pub fn save(&self, dir: &Path) {
        let new = dir.join("settings.new");
        let written = std::fs::File::create(&new).and_then(|mut f| {
            f.write_all(self.text().as_bytes())?;
            f.sync_all()
        });
        if written.is_ok() && std::fs::rename(&new, dir.join(FILE)).is_ok() {
            let _ = std::fs::remove_file(dir.join("offset"));
            let _ = std::fs::remove_file(dir.join("playstation-bluetooth"));
        }
    }

    pub fn icon(&self, id: &str, name: &str, kind: Kind) -> Icon {
        self.icons.get(id).copied().unwrap_or_else(|| Icon::of(id, name, kind))
    }

    /// Whether a stored id and name mean this device. Ids change with the cable or USB port, so
    /// the name counts too, except for controllers: people have several with the same name.
    pub fn means(id: &str, name: &str, d: &Device) -> bool {
        id == d.id || (d.kind != Kind::Controller && name == d.name)
    }

    pub fn hides(&self, d: &Device) -> bool {
        self.hidden.iter().any(|(id, name)| Settings::means(id, name, d))
    }

    pub fn show_again(&mut self, d: &Device) {
        self.hidden.retain(|id, name| !Settings::means(id, name, d));
    }

    pub fn move_to(&mut self, p: Place) {
        if p == Place::Hidden && self.place != Place::Hidden {
            self.before_hiding = self.place;
        }
        self.place = p;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn survives_a_round_trip() {
        let mut s = Settings { show: Show::Icon, size: 120, gap: 3, colour: Some(0x7CC0FF), low: 25, notify: true, ..Default::default() };
        s.move_to(Place::Tray);
        s.move_to(Place::Hidden);
        s.hidden.insert(r"logitech:\\?\hid#vid_046d&pid_c54d#7&1=2:1".into(), "A = b\tc".into());
        s.icons.insert("bluetooth:X".into(), Icon::Earbuds);
        let back = Settings::parse(&s.text());
        assert_eq!((back.place, back.before_hiding), (Place::Hidden, Place::Tray));
        assert_eq!(back.hidden.values().next().unwrap(), "A = b c");
        assert_eq!((back.icons, back.low, back.colour), (s.icons, 25, Some(0x7CC0FF)));
    }

    #[test]
    fn hidden_by_name_when_the_id_changes() {
        let dev = |id: &str, kind| Device { id: id.into(), name: "Same".into(), kind, charge: crate::devices::Charge::Percent(5), charging: false, asleep: None };
        let mut s = Settings::default();
        s.hidden.insert("dongle".into(), "Same".into());
        assert!(s.hides(&dev("cable", Kind::Mouse)) && !s.hides(&dev("other", Kind::Controller)) && s.hides(&dev("dongle", Kind::Controller)));
        s.show_again(&dev("cable", Kind::Mouse));
        assert!(s.hidden.is_empty());
    }

    #[test]
    fn nonsense_falls_back() {
        assert_eq!(Settings::parse("place=moon\nsize=7000\nlow=99\noffset=NaN\ncolour=zz\nhide=x\nicon=a\tboat\n\u{0}=\n="), Settings::default());
    }

    #[test]
    fn takes_over_old_files() {
        let d = std::env::temp_dir().join(format!("battery-bar-test-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(d.join("offset"), "12.5").unwrap();
        std::fs::write(d.join("playstation-bluetooth"), "on").unwrap();
        let s = Settings::load(&d);
        assert!(s.playstation_bluetooth);
        s.save(&d);
        assert_eq!(Settings::load(&d), s);
        assert!(!d.join("offset").exists());
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn a_mark_in_front_hides_nothing() {
        assert_eq!(Settings::parse("\u{FEFF}place=tray\r\n").place, Place::Tray);
    }

    #[test]
    fn random_files() {
        let mut d = crate::Dice(1);
        const BITS: [&str; 26] = [
            "place=", "before_hiding=", "size=", "gap=", "low=", "colour=", "offset=", "hide=", "icon=", "tray", "hidden", "\t", "\n", "\r\n", "\r", "=",
            "\0", "\u{FEFF}", "\u{1F3AE}", "-1", "1e39", "1e-45", "99999999999999999999", "+5", "mouse", "a",
        ];
        for _ in 0..20_000 {
            let text: String = (0..d.below(40)).map(|_| BITS[d.below(BITS.len())]).collect();
            let s = Settings::parse(&text);
            assert!(LOW.contains(&s.low) && s.before_hiding != Place::Hidden, "{text:?}");
            // Line ends inside names are cleaned the first time; after that nothing may change.
            let saved = Settings::parse(&s.text());
            assert_eq!(Settings::parse(&saved.text()), saved, "{text:?}");
        }
    }
}
