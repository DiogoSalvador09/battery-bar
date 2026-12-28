//! The settings window. It keeps its own copy of the settings, tells the main window when something
//! changed, and never touches files or the registry itself.

use crate::devices::{Charge, Device, Kind};
use crate::install::{self, wide};
use crate::render::{self, hex, Canvas, Fonts, Item, Look, Mask, Rgb};
use crate::settings::{Icon, Place, Settings, Show, COLOURS, GAPS, LOW, SIZES};
use std::cell::RefCell;
use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::Graphics::Dwm::DwmSetWindowAttribute;
use windows_sys::Win32::Graphics::Gdi::*;
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::HiDpi::*;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::*;
use windows_sys::Win32::System::Threading::{GetCurrentProcess, SetProcessWorkingSetSize};
use windows_sys::Win32::UI::WindowsAndMessaging::*;

/// What the main window is told, in wparam of the message it asked for.
pub const CHANGED: WPARAM = 1;
pub const STARTUP_TOGGLED: WPARAM = 2;
pub const REFRESH: WPARAM = 3;

/// What the window shows that is not in the settings file.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Extra {
    pub starts_with_windows: bool,
    pub version: &'static str,
}

// ---------- layout: what is where, in pixels at 100% ----------

type Rect = [f32; 4];

const WIDTH: f32 = 460.0;
const HEIGHT: f32 = 680.0;
const MARGIN: f32 = 20.0;
const CARD: f32 = WIDTH - 2.0 * MARGIN;
const PAD: f32 = 14.0;
const LEFT: f32 = MARGIN + PAD;
const RIGHT: f32 = WIDTH - MARGIN - PAD;
/// Choices in the Look section start here, so they line up.
const CHOICES: f32 = RIGHT - 306.0;
const BAND: Rect = [MARGIN, 16.0, CARD, 60.0];

#[derive(Clone, Debug, PartialEq)]
enum Id {
    Place(Place),
    Show(Show),
    Size(u8),
    Gap(u8),
    Colour(Option<u32>),
    /// True for up.
    Low(bool),
    Notify,
    Picture(String),
    Visible(String),
    Startup,
    Names,
    PlayStation,
    Refresh,
}

#[derive(Clone, Debug, PartialEq)]
enum Face {
    Segment(&'static str, bool),
    Swatch(Option<u32>, bool),
    Switch(bool),
    Button(&'static str),
    /// Up or down, and whether it can still go that way.
    Step(bool, bool),
    /// Faded when the device is not shown.
    Picture(Icon, bool),
}

#[derive(Clone, Debug, PartialEq)]
struct Control {
    id: Id,
    rect: Rect,
    /// Where the mouse works, sometimes more than what is drawn.
    hit: Rect,
    /// Arrow keys move between controls of the same group; 0 is no group.
    group: u8,
    /// Whether Tab stops here.
    stop: bool,
    face: Face,
    hint: String,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Style {
    Heading,
    Body,
    Muted,
    Level,
    LevelLow,
}

#[derive(Debug, PartialEq)]
struct Label {
    /// Left edge, or right edge when `right`, and vertical middle.
    x: f32,
    y: f32,
    room: f32,
    text: String,
    style: Style,
    right: bool,
    /// With the charging sign in front.
    bolt: bool,
}

#[derive(Default)]
struct Page {
    height: f32,
    cards: Vec<Rect>,
    lines: Vec<Rect>,
    /// The groove behind a row of segments or a stepper.
    tracks: Vec<Rect>,
    labels: Vec<Label>,
    controls: Vec<Control>,
}

impl Page {
    fn label(&mut self, x: f32, y: f32, room: f32, style: Style, text: impl Into<String>) {
        self.labels.push(Label { x, y, room, text: text.into(), style, right: false, bolt: false });
    }

    fn control(&mut self, id: Id, rect: Rect, face: Face) -> &mut Control {
        self.controls.push(Control { id, rect, hit: rect, group: 0, stop: true, face, hint: String::new() });
        self.controls.last_mut().unwrap()
    }

    /// One of several choices: Tab goes to the chosen one, arrows to the rest.
    fn segments(&mut self, x: f32, y: f32, w: f32, group: u8, options: Vec<(Id, &'static str, bool)>) {
        self.tracks.push([x, y, w, 32.0]);
        // Longer words get more room; short ones all end up equal.
        let share = |text: &str| text.len().max(9) as f32;
        let all: f32 = options.iter().map(|o| share(o.1)).sum();
        let mut x = x;
        for (id, text, on) in options {
            let own = w * share(text) / all;
            let c = self.control(id, [x, y, own, 32.0], Face::Segment(text, on));
            (c.group, c.stop) = (group, on);
            x += own;
        }
    }

    fn switch(&mut self, id: Id, y: f32, height: f32, on: bool) {
        self.control(id, [RIGHT - 40.0, y + (height - 20.0) / 2.0, 40.0, 20.0], Face::Switch(on)).hit = [MARGIN, y, CARD, height];
    }

    fn heading(&mut self, y: &mut f32, text: &str) {
        self.label(MARGIN + 2.0, *y + 28.0, CARD, Style::Heading, text);
        *y += 44.0;
    }

    fn divider(&mut self, y: f32) {
        self.lines.push([MARGIN, y, CARD, 1.0]);
    }
}

/// Everything in the window, from the settings and devices alone.
fn layout(set: &Settings, devices: &[Device], extra: &Extra) -> Page {
    let mut p = Page::default();
    let mut y = BAND[1] + BAND[3];

    p.heading(&mut y, "Place");
    let top = y;
    let place = |v: Place, text| (Id::Place(v), text, set.place == v);
    p.segments(LEFT, y + 14.0, RIGHT - LEFT, 1, vec![place(Place::Taskbar, "Taskbar"), place(Place::Tray, "In the ^"), place(Place::Hidden, "Hidden")]);
    p.label(LEFT, y + 62.0, RIGHT - LEFT, Style::Muted, match set.place {
        Place::Taskbar => "Right next to the tray.",
        Place::Tray => "Behind the arrow next to the clock, one number per device.",
        Place::Hidden => "Open Battery Bar from the Start menu to bring it back.",
    });
    y += 80.0;
    p.cards.push([MARGIN, top, CARD, y - top]);

    p.heading(&mut y, "Look");
    let top = y;
    y += 6.0;
    let choices: [(&str, Vec<(Id, &'static str, bool)>); 3] = [
        ("Show", [(Show::Both, "Icon and number"), (Show::Icon, "Only icon"), (Show::Number, "Only number")].map(|(v, t)| (Id::Show(v), t, set.show == v)).into()),
        ("Size", SIZES.map(|(v, t)| (Id::Size(v), t, set.size == v)).into()),
        ("Spacing", GAPS.map(|(v, t)| (Id::Gap(v), t, set.gap == v)).into()),
    ];
    for (i, (name, options)) in choices.into_iter().enumerate() {
        p.label(LEFT, y + 22.0, 80.0, Style::Body, name);
        p.segments(CHOICES, y + 6.0, RIGHT - CHOICES, 2 + i as u8, options);
        y += 44.0;
    }
    p.label(LEFT, y + 22.0, 80.0, Style::Body, "Colour");
    let known = COLOURS.iter().any(|c| c.0 == set.colour);
    for (i, (colour, name)) in COLOURS.into_iter().enumerate() {
        let on = colour == set.colour;
        let x = CHOICES + 3.0 + (RIGHT - CHOICES - 28.0) / 8.0 * i as f32;
        let c = p.control(Id::Colour(colour), [x, y + 11.0, 22.0, 22.0], Face::Swatch(colour, on));
        c.hit = [x - 6.0, y + 4.0, 34.0, 36.0];
        (c.group, c.stop, c.hint) = (5, on || (!known && i == 0), name.into());
    }
    y += 44.0;
    if set.place == Place::Tray {
        p.label(LEFT, y + 9.0, RIGHT - LEFT, Style::Muted, "These are for the taskbar. In the ^ there are only numbers.");
        y += 22.0;
    }
    y += 6.0;
    p.cards.push([MARGIN, top, CARD, y - top]);

    p.heading(&mut y, "Low battery");
    p.cards.push([MARGIN, y, CARD, 100.0]);
    p.label(LEFT, y + 25.0, 200.0, Style::Body, "Turn red at");
    let x = RIGHT - 122.0;
    p.tracks.push([x, y + 9.0, 122.0, 32.0]);
    p.labels.push(Label { x: x + 61.0, y: y + 25.0, room: 0.0, text: format!("{}%", set.low), style: Style::Body, right: false, bolt: false });
    for (up, x) in [(false, x), (true, RIGHT - 36.0)] {
        let can = if up { set.low < *LOW.end() } else { set.low > *LOW.start() };
        let c = p.control(Id::Low(up), [x, y + 9.0, 36.0, 32.0], Face::Step(up, can));
        c.group = 6;
    }
    p.divider(y + 50.0);
    p.label(LEFT, y + 75.0, 320.0, Style::Body, "Notify me when a battery is low");
    p.switch(Id::Notify, y + 50.0, 50.0, set.notify);
    y += 100.0;

    p.heading(&mut y, "Devices");
    let top = y;
    let rows = rows(set, devices);
    for (i, r) in rows.iter().enumerate() {
        if i > 0 {
            p.divider(y);
        }
        let mid = y + 28.0;
        let c = p.control(Id::Picture(r.id.into()), [MARGIN + 8.0, y + 8.0, 40.0, 40.0], Face::Picture(r.icon, r.shown));
        c.hint = "Click for the next picture, right-click to go back".into();
        p.switch(Id::Visible(r.id.into()), y, 56.0, r.shown);
        p.controls.last_mut().unwrap().hit = [RIGHT - 56.0, y, 56.0 + PAD, 56.0];
        let x = MARGIN + 58.0;
        let mut room = RIGHT - 60.0 - x;
        if !r.level.is_empty() {
            let style = if r.low { Style::LevelLow } else { Style::Level };
            p.labels.push(Label { x: RIGHT - 58.0, y: mid, room: 60.0, text: r.level.clone(), style, right: true, bolt: r.charging });
            room -= if r.charging { 62.0 } else { 48.0 };
        }
        if r.note.is_empty() {
            p.label(x, mid, room, Style::Body, r.name);
        } else {
            p.label(x, mid - 9.0, room, Style::Body, r.name);
            p.label(x, mid + 10.0, room, Style::Muted, r.note);
        }
        y += 56.0;
    }
    if rows.is_empty() {
        p.label(LEFT, y + 25.0, RIGHT - LEFT, Style::Body, "No wireless devices yet");
        p.label(LEFT, y + 45.0, RIGHT - LEFT, Style::Muted, "Turn one on, or move your mouse to wake it.");
        y += 68.0;
    }
    p.cards.push([MARGIN, top, CARD, y - top]);

    p.heading(&mut y, "General");
    p.cards.push([MARGIN, y, CARD, 168.0]);
    for (id, name, on, h) in [
        (Id::Startup, "Start with Windows", extra.starts_with_windows, 50.0),
        (Id::Names, "Show names on hover", set.names_on_hover, 50.0),
        (Id::PlayStation, "Read PlayStation controllers over Bluetooth", set.playstation_bluetooth, 68.0),
    ] {
        if id != Id::Startup {
            p.divider(y);
        }
        p.label(LEFT, if h > 50.0 { y + 24.0 } else { y + 25.0 }, 330.0, Style::Body, name);
        if h > 50.0 {
            p.label(LEFT, y + 44.0, 336.0, Style::Muted, "A few older games miss it until you turn it off and on.");
        }
        p.switch(id, y, h, on);
        y += h;
    }

    y += 20.0;
    p.label(MARGIN + 2.0, y + 16.0, 200.0, Style::Muted, format!("Battery Bar {}", extra.version));
    p.control(Id::Refresh, [WIDTH - MARGIN - 104.0, y, 104.0, 32.0], Face::Button("Refresh now"));
    p.height = y + 32.0 + 20.0;
    p
}

struct Row<'a> {
    id: &'a str,
    name: &'a str,
    icon: Icon,
    level: String,
    note: &'static str,
    low: bool,
    charging: bool,
    shown: bool,
}

/// Connected devices, then the hidden ones that are away, so those can be shown again too.
fn rows<'a>(set: &'a Settings, devices: &'a [Device]) -> Vec<Row<'a>> {
    let here = devices.iter().map(|d| Row {
        id: &d.id, name: &d.name, icon: set.icon(&d.id, &d.name, d.kind), level: d.charge.text(),
        note: if d.charging { "Charging" } else if d.asleep.is_some() { "Asleep" } else { "" },
        low: render::is_low(d, set), charging: d.charging, shown: !set.hides(d),
    });
    let away = set.hidden.iter().filter(|(id, name)| !devices.iter().any(|d| Settings::means(id, name, d))).map(|(id, name)| Row {
        id, name, icon: set.icon(id, name, Kind::Other), level: String::new(), note: "Not connected", low: false, charging: false, shown: false,
    });
    here.chain(away).collect()
}

/// Does what a control is for. Returns what to tell the main window, if anything changed.
fn act(id: &Id, back: bool, set: &mut Settings, devices: &[Device], extra: &mut Extra) -> Option<WPARAM> {
    let old = set.clone();
    let device = |id: &str| devices.iter().find(|d| d.id == id);
    match id {
        Id::Place(p) => set.move_to(*p),
        Id::Show(v) => set.show = *v,
        Id::Size(v) => set.size = *v,
        Id::Gap(v) => set.gap = *v,
        Id::Colour(v) => set.colour = *v,
        Id::Low(up) => set.low = if *up { set.low / 5 * 5 + 5 } else { set.low.saturating_sub(1) / 5 * 5 }.clamp(*LOW.start(), *LOW.end()),
        Id::Notify => set.notify = !set.notify,
        Id::Picture(id) => {
            let name = device(id).map(|d| &d.name).or(set.hidden.get(id)).cloned()?;
            let own = Icon::of(id, &name, device(id).map_or(Kind::Other, |d| d.kind));
            let n = Icon::ALL.len();
            let next = Icon::ALL[(set.icons.get(id).map_or(own, |i| *i) as usize + if back { n - 1 } else { 1 }) % n];
            // The one it has by itself needs no line in the file. For a device that is away we cannot be sure.
            if next == own && device(id).is_some() {
                set.icons.remove(id);
            } else {
                set.icons.insert(id.clone(), next);
            }
        }
        Id::Visible(id) => match device(id) {
            Some(d) if set.hides(d) => {
                set.show_again(d);
                if set.icons.get(id) == Some(&Icon::of(id, &d.name, d.kind)) {
                    set.icons.remove(id);
                }
            }
            Some(d) => {
                set.hidden.insert(id.clone(), d.name.clone());
                // Only the name is kept, so without this a hidden mouse that is away would turn into a battery.
                set.icons.entry(id.clone()).or_insert(Icon::of(id, &d.name, d.kind));
            }
            None => {
                set.hidden.remove(id)?;
            }
        },
        Id::Names => set.names_on_hover = !set.names_on_hover,
        Id::PlayStation => set.playstation_bluetooth = !set.playstation_bluetooth,
        Id::Startup => {
            extra.starts_with_windows = !extra.starts_with_windows;
            return Some(STARTUP_TOGGLED);
        }
        Id::Refresh => return Some(REFRESH),
    }
    (*set != old).then_some(CHANGED)
}

fn inside(r: Rect, x: f32, y: f32) -> bool {
    x >= r[0] && y >= r[1] && x < r[0] + r[2] && y < r[1] + r[3]
}

/// Where Tab goes from here.
fn next_stop(p: &Page, from: Option<&Id>, back: bool) -> Option<Id> {
    let n = p.controls.len();
    let at = from.and_then(|f| p.controls.iter().position(|c| c.id == *f));
    let start = at.unwrap_or(if back { 0 } else { n - 1 });
    // The rest of a group is passed over, so Tab leaves it at once.
    let group = at.map_or(0, |i| p.controls[i].group);
    (1..=n).map(|i| &p.controls[(start + if back { n - i } else { i }) % n]).find(|c| c.stop && (group == 0 || group == 6 || c.group != group)).map(|c| c.id.clone())
}

/// Where an arrow key goes within a group.
fn neighbour(p: &Page, from: &Id, forward: bool) -> Option<Id> {
    let c = p.controls.iter().find(|c| c.id == *from).filter(|c| c.group > 0)?;
    if let Id::Low(_) = c.id {
        return Some(Id::Low(forward));
    }
    let group: Vec<&Id> = p.controls.iter().filter(|o| o.group == c.group).map(|o| &o.id).collect();
    let at = group.iter().position(|i| *i == from)?;
    Some(group[(at + if forward { 1 } else { group.len() - 1 }) % group.len()].clone())
}

// ---------- drawing ----------

struct Theme {
    back: Rgb,
    card: Rgb,
    edge: Rgb,
    ink: Rgb,
    muted: Rgb,
    /// Laid over things in small amounts.
    tint: Rgb,
    track: Rgb,
    raised: Rgb,
    outline: Rgb,
    low: Rgb,
    bolt: Rgb,
}

const DARK: Theme = Theme {
    back: hex(0x202020), card: hex(0x2B2B2B), edge: hex(0x363636), ink: hex(0xFFFFFF), muted: hex(0xA8A8A8), tint: hex(0xFFFFFF),
    track: hex(0x222222), raised: hex(0x3D3D3D), outline: hex(0x9A9A9A), low: hex(0xFF99A4), bolt: hex(0x7CC0FF),
};
const LIGHT: Theme = Theme {
    back: hex(0xF3F3F3), card: hex(0xFDFDFD), edge: hex(0xE4E4E4), ink: hex(0x1B1B1B), muted: hex(0x5F5F5F), tint: hex(0x000000),
    track: hex(0xF0F0F0), raised: hex(0xFFFFFF), outline: hex(0x868686), low: hex(0xC42B1C), bolt: hex(0x0067C0),
};
const ACCENT: Rgb = hex(0xE0254A);
const WHITE: Rgb = hex(0xFFFFFF);

struct View {
    set: Settings,
    devices: Vec<Device>,
    extra: Extra,
    light: bool,
    /// The taskbar can be dark while apps are light.
    light_taskbar: bool,
    scale: f32,
    /// Of the inside of the window, in real pixels.
    size: (usize, usize),
    /// At 100% scaling.
    scroll: f32,
    hover: Option<Id>,
    pressed: Option<Id>,
    focus: Option<Id>,
    /// Only after a key was used, as everywhere in Windows.
    show_focus: bool,
    bar_hover: bool,
    /// Where on the scroll bar it was taken.
    drag: Option<f32>,
}

impl View {
    fn page(&self) -> Page {
        layout(&self.set, &self.devices, &self.extra)
    }

    fn tall(&self) -> f32 {
        self.size.1 as f32 / self.scale
    }

    fn scroll_to(&mut self, to: f32) {
        self.scroll = to.min(self.page().height - self.tall()).max(0.0);
    }

    fn show_control(&mut self, id: &Id) {
        let p = self.page();
        if let Some(c) = p.controls.iter().find(|c| c.id == *id) {
            let (a, b) = (c.rect[1] - 60.0, c.rect[1] + c.rect[3] + 40.0);
            if a < self.scroll {
                self.scroll_to(a);
            } else if b > self.scroll + self.tall() {
                self.scroll_to(b - self.tall());
            }
        }
    }

    /// Top and height of the scroll bar's handle, when there is more than fits.
    fn thumb(&self, height: f32) -> Option<(f32, f32)> {
        let (tall, room) = (self.tall(), self.tall() - 8.0);
        if height <= tall + 0.5 {
            return None;
        }
        let h = (room * tall / height).max(32.0);
        Some((4.0 + (room - h) * self.scroll / (height - tall), h))
    }

    fn draw(&self) -> Canvas {
        let t = if self.light { &LIGHT } else { &DARK };
        let s = self.scale;
        let mut c = Canvas::new(self.size.0, self.size.1);
        let [r, g, b] = t.back.map(|v| (v * 255.0 + 0.5) as u8);
        c.px.fill([b, g, r, 255]);
        let page = self.page();
        let mut p = Painter { c, t, s, scroll: (self.scroll * s).round(), fonts: Fonts::new(), middles: Vec::new() };
        for r in &page.cards {
            p.rect(*r, 8.0, 0.0, t.card, 1.0);
            p.rect(*r, 8.0, 1.0, t.edge, 1.0);
        }
        for r in &page.lines {
            p.rect(*r, 0.0, 0.0, t.edge, 1.0);
        }
        for r in &page.tracks {
            p.rect(*r, 6.0, 0.0, t.track, 1.0);
            p.rect(*r, 6.0, 1.0, t.edge, 1.0);
        }
        self.preview(&mut p);
        for l in &page.labels {
            let (px, weight, ink) = match l.style {
                Style::Heading => (14.0, 600, t.ink),
                Style::Body => (14.0, 400, t.ink),
                Style::Muted => (12.0, 400, t.muted),
                Style::Level => (14.0, 400, t.muted),
                Style::LevelLow => (14.0, 600, t.low),
            };
            if !p.visible(l.y - 12.0, 24.0) {
                continue;
            }
            // No room means centred on x: the number in the stepper.
            let align = if l.room == 0.0 { 0.5 } else if l.right { 1.0 } else { 0.0 };
            let w = p.text(&l.text, l.x, l.y, if l.room == 0.0 { 200.0 } else { l.room }, align, px, weight, ink, 1.0);
            if l.bolt {
                let m = render::bolt(15.0 * s).trim();
                p.mask(&m, l.x - w - 3.0 - m.w as f32 / s, l.y - m.h as f32 / s / 2.0, t.bolt, 1.0);
            }
        }
        for c in &page.controls {
            if p.visible(c.rect[1] - 4.0, c.rect[3] + 8.0) {
                self.control(&mut p, c);
            }
        }
        if let Some(c) = page.controls.iter().find(|c| self.show_focus && Some(&c.id) == self.focus.as_ref()) {
            let (out, radius) = match c.face {
                Face::Swatch(..) => (6.0, 20.0),
                Face::Switch(_) => (4.0, 14.0),
                _ => (2.0, 7.0),
            };
            let r = grow(c.rect, out);
            p.rect(r, radius, 2.0, t.ink, 1.0);
            p.rect(grow(r, -2.0), radius - 2.0, 1.0, t.card, 1.0);
        }
        let asked = self.hover.as_ref().or(self.focus.as_ref().filter(|_| self.show_focus));
        if let Some(c) = page.controls.iter().find(|c| Some(&c.id) == asked && !c.hint.is_empty() && self.pressed.is_none()) {
            self.hint(&mut p, c);
        }
        if let Some((y, h)) = self.thumb(page.height) {
            p.scroll = 0.0;
            let w = if self.bar_hover || self.drag.is_some() { 6.0 } else { 3.0 };
            p.rect([WIDTH - 4.0 - w, y, w, h], w / 2.0, 0.0, t.outline, 0.8);
        }
        p.c
    }

    fn preview(&self, p: &mut Painter) {
        if !p.visible(BAND[1], BAND[3]) {
            return;
        }
        let light = self.light_taskbar;
        let (back, edge) = if light { (hex(0xE9EEF4), hex(0xD3D9E0)) } else { (hex(0x17181B), hex(0x34363B)) };
        let (ink, muted) = if light { (LIGHT.ink, LIGHT.muted) } else { (DARK.ink, DARK.muted) };
        p.rect(BAND, 8.0, 0.0, back, 1.0);
        p.rect(BAND, 8.0, 1.0, edge, 1.0);
        let mid = BAND[1] + BAND[3] / 2.0;
        // The rest of a taskbar, so it is clear where this is: the clock and the arrow.
        let right = BAND[0] + BAND[2] - 14.0;
        p.text("12:30", right, mid, 60.0, 1.0, 12.0, 400, ink, 0.85);
        let arrow = right - 50.0;
        p.stroke([arrow - 4.5, mid + 2.0], [arrow, mid - 2.5], 1.3, ink, 0.85);
        p.stroke([arrow, mid - 2.5], [arrow + 4.5, mid + 2.0], 1.3, ink, 0.85);
        let edge_x = arrow - 14.0;
        let mut left = BAND[0] + 14.0;
        let examples = self.devices.is_empty();
        let own: Vec<Device> = if examples { examples_of() } else { self.devices.iter().filter(|d| !self.set.hides(d)).cloned().collect() };
        if examples && self.set.place != Place::Hidden {
            left += p.text("Example", left, mid, 80.0, 0.0, 12.0, 400, muted, 1.0) + 10.0;
        }
        match self.set.place {
            Place::Hidden => {
                p.text("Nothing on the taskbar", left, mid, 240.0, 0.0, 12.0, 400, muted, 1.0);
            }
            Place::Taskbar => {
                // Real size, so when there are too many the last ones are only counted.
                let mut n = own.len();
                loop {
                    let items: Vec<Item> = own[..n].iter().map(|device| Item { device, shown: 1.0 }).collect();
                    let strip = render::strip(&items, &Look { settings: &self.set, scale: p.s, height: (48.0 * p.s) as usize, light, hover: false });
                    let room = edge_x - left - if n < own.len() { 52.0 } else { 0.0 };
                    if strip.w as f32 / p.s > room && n > 1 {
                        n -= 1;
                        continue;
                    }
                    if n < own.len() {
                        p.text(&format!("{} more", own.len() - n), left, mid, 60.0, 0.0, 12.0, 400, muted, 1.0);
                    }
                    p.over(&strip, edge_x - strip.w as f32 / p.s, mid - 24.0);
                    break;
                }
            }
            Place::Tray => {
                let mut x = edge_x;
                let n = own.len().min(((edge_x - left - 52.0) / 32.0) as usize);
                if n > 0 {
                    // The little window the arrow opens.
                    let w = 32.0 * n as f32 + 8.0;
                    p.rect([x - w, mid - 17.0, w, 34.0], 6.0, 0.0, ink, 0.06);
                    p.rect([x - w, mid - 17.0, w, 34.0], 6.0, 1.0, ink, 0.16);
                    x -= 4.0;
                }
                for d in own[..n].iter().rev() {
                    let low = render::is_low(d, &self.set);
                    let bolt = if light { LIGHT.bolt } else { DARK.bolt };
                    x -= 32.0;
                    if low {
                        p.rect([x + 2.0, mid - 9.0, 28.0, 18.0], 4.0, 0.0, render::LOW, 1.0);
                    }
                    let level = d.charge.text();
                    p.text(level.trim_end_matches('%'), x + 16.0, mid, 32.0, 0.5, 12.0, 600, if low { WHITE } else if d.charging { bolt } else { ink }, 1.0);
                }
                if n < own.len() {
                    p.text(&format!("{} more", own.len() - n), left, mid, 60.0, 0.0, 12.0, 400, muted, 1.0);
                }
            }
        }
    }

    fn control(&self, p: &mut Painter, c: &Control) {
        let t = p.t;
        let (hover, down) = (self.hover.as_ref() == Some(&c.id), self.pressed.as_ref() == Some(&c.id));
        // Pressed is quieter than hover, as in Windows' own controls.
        let tint = if down { 0.04 } else if hover { 0.08 } else { 0.0 };
        let r = c.rect;
        let (mx, my) = (r[0] + r[2] / 2.0, r[1] + r[3] / 2.0);
        match &c.face {
            Face::Segment(text, on) => {
                let r = grow(r, -3.0);
                if *on {
                    p.rect(r, 4.0, 0.0, t.raised, 1.0);
                    p.rect(r, 4.0, 1.0, t.tint, 0.09);
                    p.rect([mx - 8.0, r[1] + r[3] - 3.0, 16.0, 3.0], 1.5, 0.0, ACCENT, 1.0);
                } else {
                    p.rect(r, 4.0, 0.0, t.tint, tint);
                }
                p.text(text, mx, my, r[2], 0.5, 13.0, 400, if *on || hover { t.ink } else { t.muted }, 1.0);
            }
            Face::Swatch(colour, on) => {
                if *on {
                    p.rect(grow(r, 4.0), 20.0, 2.0, t.ink, 1.0);
                } else if hover {
                    p.rect(grow(r, 4.0), 20.0, 2.0, t.tint, if down { 0.15 } else { 0.25 });
                }
                match colour {
                    Some(v) => p.rect(r, 20.0, 0.0, hex(*v), 1.0),
                    None => p.halves(r),
                }
                p.rect(r, 20.0, 1.0, t.tint, 0.28);
            }
            Face::Switch(on) => {
                let (w, h) = if down { (17.0, 14.0) } else if hover { (14.0, 14.0) } else { (12.0, 12.0) };
                let x = if *on { r[0] + r[2] - 10.0 - w + 6.0 } else { r[0] + 4.0 };
                let x = x + if hover && !down { if *on { 1.0 } else { -1.0 } } else { 0.0 };
                if *on {
                    p.rect(r, 10.0, 0.0, ACCENT, if down { 0.8 } else if hover { 0.9 } else { 1.0 });
                } else {
                    p.rect(r, 10.0, 0.0, t.tint, 0.03 + tint);
                    p.rect(r, 10.0, 1.0, t.outline, 1.0);
                }
                p.rect([x, my - h / 2.0, w, h], h / 2.0, 0.0, if *on { WHITE } else { t.muted }, 1.0);
            }
            Face::Button(text) => {
                p.rect(r, 5.0, 0.0, t.raised, if down { 0.5 } else { 1.0 });
                p.rect(r, 5.0, 0.0, t.tint, if hover && !down { 0.05 } else { 0.0 });
                p.rect(r, 5.0, 1.0, t.tint, 0.12);
                p.text(text, mx, my, r[2], 0.5, 14.0, 400, t.ink, if down { 0.75 } else { 1.0 });
            }
            Face::Step(up, can) => {
                if *can {
                    p.rect(grow(r, -3.0), 4.0, 0.0, t.tint, tint);
                }
                let a = if *can { 1.0 } else { 0.35 };
                p.stroke([mx - 5.0, my], [mx + 5.0, my], 1.3, t.ink, a);
                if *up {
                    p.stroke([mx, my - 5.0], [mx, my + 5.0], 1.3, t.ink, a);
                }
            }
            Face::Picture(icon, shown) => {
                p.rect(r, 5.0, 0.0, t.tint, 0.04 + tint);
                let m = render::icon(*icon, 24.0 * p.s);
                p.mask(&m, mx - 12.0, my - 12.0, t.ink, if *shown { 1.0 } else { 0.45 });
            }
        }
    }

    /// A tooltip, drawn inside the window so it needs no window or timer of its own.
    fn hint(&self, p: &mut Painter, c: &Control) {
        let m = p.fonts.text(&c.hint, 12.0 * p.s, 400);
        let (w, h) = (m.w as f32 / p.s + 18.0, 28.0);
        let x = (c.rect[0] + c.rect[2] / 2.0 - w / 2.0).clamp(8.0, WIDTH - 12.0 - w);
        let below = c.rect[1] + c.rect[3] + 9.0;
        let y = if below + h > self.scroll + self.tall() - 4.0 { c.rect[1] - 9.0 - h } else { below };
        let t = p.t;
        for i in 1..=4 {
            p.rect(grow([x, y + 2.0, w, h], i as f32), 5.0 + i as f32, 0.0, [0.0; 3], if self.light { 0.025 } else { 0.07 });
        }
        p.rect([x, y, w, h], 5.0, 0.0, if self.light { t.card } else { t.raised }, 1.0);
        p.rect([x, y, w, h], 5.0, 1.0, t.tint, 0.14);
        p.text(&c.hint, x + 9.0, y + h / 2.0, w, 0.0, 12.0, 400, t.ink, 1.0);
    }
}

fn examples_of() -> Vec<Device> {
    [("Headset", Kind::Headset, 82), ("Mouse", Kind::Mouse, 54), ("Controller", Kind::Controller, 35)]
        .map(|(name, kind, p)| Device { id: String::new(), name: name.into(), kind, charge: Charge::Percent(p), charging: false, asleep: None }).into()
}

fn grow(r: Rect, by: f32) -> Rect {
    [r[0] - by, r[1] - by, r[2] + 2.0 * by, r[3] + 2.0 * by]
}

/// Takes positions at 100% on the page and puts them on whole pixels of the window.
struct Painter<'a> {
    c: Canvas,
    t: &'a Theme,
    s: f32,
    /// In real pixels.
    scroll: f32,
    fonts: Fonts,
    /// Middle of a capital letter, per text size and weight.
    middles: Vec<(f32, i32, f32)>,
}

impl Painter<'_> {
    fn visible(&self, y: f32, h: f32) -> bool {
        (y + h) * self.s > self.scroll && y * self.s < self.scroll + self.c.h as f32
    }

    fn rect(&mut self, r: Rect, radius: f32, border: f32, rgb: Rgb, alpha: f32) {
        if alpha <= 0.0 || !self.visible(r[1], r[3]) {
            return;
        }
        let snap = |v: f32| (v * self.s).round();
        let (x, y) = (snap(r[0]), snap(r[1]));
        let r = [x, y - self.scroll, (snap(r[0] + r[2]) - x).max(1.0), (snap(r[1] + r[3]) - y).max(1.0)];
        self.c.round_rect(r, radius * self.s, if border > 0.0 { (border * self.s).floor().max(1.0) } else { 0.0 }, rgb, alpha);
    }

    fn mask(&mut self, m: &Mask, x: f32, y: f32, rgb: Rgb, alpha: f32) {
        self.c.mask(m, x * self.s, (y * self.s).round() - self.scroll, rgb, alpha);
    }

    /// One line, shortened to fit. `align` 0 puts x at the left, 0.5 in the middle, 1 at the right. Returns its width.
    #[allow(clippy::too_many_arguments)]
    fn text(&mut self, text: &str, x: f32, y: f32, room: f32, align: f32, px: f32, weight: i32, rgb: Rgb, alpha: f32) -> f32 {
        let middle = match self.middles.iter().find(|m| (m.0, m.1) == (px, weight)) {
            Some(m) => m.2,
            None => {
                let m = self.fonts.text("H", px * self.s, weight);
                let ink = |y: &usize| m.cov[y * m.w..(y + 1) * m.w].iter().any(|c| *c > 100);
                let (a, b) = ((0..m.h).find(ink).unwrap_or(0), (0..m.h).rev().find(ink).unwrap_or(m.h));
                self.middles.push((px, weight, (a + b + 1) as f32 / 2.0));
                (a + b + 1) as f32 / 2.0
            }
        };
        let m = self.fonts.fit(text, px * self.s, weight, (room * self.s) as usize + 2);
        self.c.mask(&m, x * self.s - m.w as f32 * align, (y * self.s - middle).round() - self.scroll, rgb, alpha);
        m.w as f32 / self.s
    }

    fn stroke(&mut self, a: [f32; 2], b: [f32; 2], width: f32, rgb: Rgb, alpha: f32) {
        let on = |p: [f32; 2]| [p[0] * self.s, p[1] * self.s - self.scroll];
        let (a, b, w) = (on(a), on(b), width * self.s / 2.0);
        let d = [b[0] - a[0], b[1] - a[1]];
        for y in (a[1].min(b[1]) - w - 1.0) as isize..=(a[1].max(b[1]) + w + 1.0) as isize {
            for x in (a[0].min(b[0]) - w - 1.0) as isize..=(a[0].max(b[0]) + w + 1.0) as isize {
                let p = [x as f32 + 0.5 - a[0], y as f32 + 0.5 - a[1]];
                let k = ((p[0] * d[0] + p[1] * d[1]) / (d[0] * d[0] + d[1] * d[1])).clamp(0.0, 1.0);
                let away = (p[0] - k * d[0]).hypot(p[1] - k * d[1]);
                self.c.blend(x, y, rgb, (w - away + 0.5).clamp(0.0, 1.0) * alpha);
            }
        }
    }

    /// The swatch for "Automatic": half white, half black.
    fn halves(&mut self, r: Rect) {
        self.rect(r, 20.0, 0.0, WHITE, 1.0);
        let (cx, cy, radius) = ((r[0] + r[2] / 2.0) * self.s, (r[1] + r[3] / 2.0) * self.s - self.scroll, r[2] * self.s / 2.0);
        for y in (cy - radius) as isize..=(cy + radius) as isize {
            for x in (cx - radius) as isize..=(cx + radius) as isize {
                let (dx, dy) = (x as f32 + 0.5 - cx, y as f32 + 0.5 - cy);
                let cov = (radius - dx.hypot(dy) + 0.5).clamp(0.0, 1.0) * ((dx + dy) * 0.707 + 0.5).clamp(0.0, 1.0);
                self.c.blend(x, y, hex(0x1A1A1A), cov);
            }
        }
    }

    fn over(&mut self, top: &Canvas, x: f32, y: f32) {
        let (ox, oy) = ((x * self.s).round() as isize, (y * self.s).round() as isize - self.scroll as isize);
        for ty in 0..top.h {
            for tx in 0..top.w {
                let (x, y) = (ox + tx as isize, oy + ty as isize);
                if x >= 0 && y >= 0 && (x as usize) < self.c.w && (y as usize) < self.c.h {
                    let s = top.px[ty * top.w + tx];
                    let d = &mut self.c.px[y as usize * self.c.w + x as usize];
                    for i in 0..4 {
                        d[i] = s[i].saturating_add(((d[i] as u32 * (255 - s[3] as u32) + 127) / 255) as u8);
                    }
                }
            }
        }
    }
}

// ---------- the window ----------

struct Panel {
    hwnd: HWND,
    owner: HWND,
    message: u32,
    icons: [HICON; 2],
    view: View,
}

impl Drop for Panel {
    fn drop(&mut self) {
        for i in self.icons {
            unsafe { DestroyIcon(i) };
        }
    }
}

thread_local! {
    static PANEL: RefCell<Option<Panel>> = const { RefCell::new(None) };
}

fn with<R>(f: impl FnOnce(&mut Panel) -> R) -> Option<R> {
    // Windows can call back into us while we are inside a call; those are safe to skip.
    PANEL.with(|p| p.try_borrow_mut().ok()?.as_mut().map(f))
}

const STYLE: u32 = WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX | WS_THICKFRAME;
const THEME_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize";
const WM_MOUSELEAVE: u32 = 0x02A3;

/// Shows the window, or brings the one there is to the front.
pub fn open(owner: HWND, message: u32, settings: &Settings, devices: &[Device], state: Extra) {
    if !is_open() && !create(owner, message, settings, devices, state) {
        return;
    }
    settings_changed(settings, state);
    devices_changed(devices);
    if let Some(hwnd) = with(|p| p.hwnd) {
        unsafe {
            ShowWindow(hwnd, if IsIconic(hwnd) != 0 { SW_RESTORE } else { SW_SHOW });
            SetForegroundWindow(hwnd);
        }
    }
}

pub fn is_open() -> bool {
    with(|_| ()).is_some()
}

/// The values as they are in the window, for the main window to apply and save.
pub fn settings() -> Option<Settings> {
    with(|p| p.view.set.clone())
}

pub fn devices_changed(devices: &[Device]) {
    with(|p| {
        if p.view.devices != devices {
            p.view.devices = devices.to_vec();
            p.refresh();
        }
    });
}

/// For changes made elsewhere while the window is open, such as dragging the batteries or the
/// right-click menu. Without it the next change made here would undo them.
pub fn settings_changed(settings: &Settings, state: Extra) {
    with(|p| {
        if p.view.set != *settings || p.view.extra != state {
            (p.view.set, p.view.extra) = (settings.clone(), state);
            p.refresh();
        }
    });
}

fn is_light(value: &str) -> bool {
    // Windows without this value is light.
    install::read_number(THEME_KEY, value) != Some(0)
}

/// Outer size for an inside of this height at 100%.
fn outer(height: f32, dpi: u32) -> (i32, i32) {
    let s = dpi as f32 / 96.0;
    let mut r = RECT { left: 0, top: 0, right: (WIDTH * s).round() as i32, bottom: (height * s).round() as i32 };
    unsafe { AdjustWindowRectExForDpi(&mut r, STYLE, 0, 0, dpi) };
    (r.right - r.left, r.bottom - r.top)
}

fn work_area(hwnd: HWND) -> RECT {
    unsafe {
        let mut mi: MONITORINFO = std::mem::zeroed();
        mi.cbSize = std::mem::size_of::<MONITORINFO>() as u32;
        GetMonitorInfoW(MonitorFromWindow(hwnd, MONITOR_DEFAULTTOPRIMARY), &mut mi);
        mi.rcWork
    }
}

/// Makes the window without showing it.
fn create(owner: HWND, message: u32, settings: &Settings, devices: &[Device], extra: Extra) -> bool {
    unsafe {
        let instance = GetModuleHandleW(std::ptr::null());
        let class = wide("battery_bar_settings");
        let mut wc: WNDCLASSW = std::mem::zeroed();
        wc.lpfnWndProc = Some(on_message);
        wc.hInstance = instance;
        wc.hCursor = LoadCursorW(std::ptr::null_mut(), IDC_ARROW);
        wc.lpszClassName = class.as_ptr();
        RegisterClassW(&wc);
        let work = work_area(owner);
        // Made on the right monitor first: only then its scaling is known.
        let hwnd = CreateWindowExW(
            0, class.as_ptr(), wide("Battery Bar settings").as_ptr(), STYLE, work.left, work.top, 1, 1,
            std::ptr::null_mut(), std::ptr::null_mut(), instance, std::ptr::null(),
        );
        if hwnd.is_null() {
            return false;
        }
        let dpi = GetDpiForWindow(hwnd).max(96);
        let icons = [(ICON_SMALL, SM_CXSMICON), (ICON_BIG, SM_CXICON)].map(|(which, size)| {
            let size = GetSystemMetricsForDpi(size, dpi);
            let icon = LoadImageW(instance, 1 as *const u16, IMAGE_ICON, size, size, 0) as HICON;
            SendMessageW(hwnd, WM_SETICON, which as WPARAM, icon as LPARAM);
            icon
        });
        let view = View {
            set: settings.clone(), devices: devices.to_vec(), extra, light: is_light("AppsUseLightTheme"), light_taskbar: crate::light_taskbar(),
            scale: dpi as f32 / 96.0, size: (1, 1), scroll: 0.0, hover: None, pressed: None, focus: None, show_focus: false, bar_hover: false, drag: None,
        };
        let light = view.light;
        PANEL.with(|p| *p.borrow_mut() = Some(Panel { hwnd, owner, message, icons, view }));
        title_bar(hwnd, light);
        let (w, h) = outer(HEIGHT, dpi);
        let h = h.min(work.bottom - work.top);
        SetWindowPos(hwnd, std::ptr::null_mut(), (work.left + work.right - w) / 2, (work.top + work.bottom - h) / 2, w, h, SWP_NOZORDER | SWP_NOACTIVATE);
        true
    }
}

/// The title bar in the colour of the window, dark or light. Older Windows ignores what it does not know.
fn title_bar(hwnd: HWND, light: bool) {
    let back = if light { LIGHT.back } else { DARK.back }.map(|v| (v * 255.0 + 0.5) as u32);
    for (attribute, value) in [(20, !light as u32), (35, back[2] << 16 | back[1] << 8 | back[0])] {
        unsafe { DwmSetWindowAttribute(hwnd, attribute, &value as *const u32 as *const _, 4) };
    }
}

impl Panel {
    fn redraw(&self) {
        unsafe { InvalidateRect(self.hwnd, std::ptr::null(), 0) };
    }

    /// After the page may have changed: keeps the scroll position and focus on something that exists.
    fn refresh(&mut self) {
        self.view.scroll_to(self.view.scroll);
        let p = self.view.page();
        if self.view.focus.as_ref().is_some_and(|f| !p.controls.iter().any(|c| c.id == *f)) {
            self.view.focus = Some(Id::Place(self.view.set.place));
        }
        self.redraw();
    }

    fn act(&mut self, id: &Id, back: bool) {
        let v = &mut self.view;
        if let Some(action) = act(id, back, &mut v.set, &v.devices, &mut v.extra) {
            unsafe { PostMessageW(self.owner, self.message, action, 0) };
        }
        self.refresh();
    }

    fn at(&self, x: f32, y: f32) -> Option<Id> {
        self.view.page().controls.into_iter().find(|c| inside(c.hit, x, y + self.view.scroll)).map(|c| c.id)
    }

    fn mouse_moved(&mut self, x: f32, y: f32) {
        if let Some(grip) = self.view.drag {
            let height = self.view.page().height;
            if let Some((_, h)) = self.view.thumb(height) {
                let tall = self.view.tall();
                self.view.scroll_to((y - grip - 4.0) / (tall - 8.0 - h) * (height - tall));
                self.redraw();
            }
            return;
        }
        let bar = self.on_bar(x);
        let mut hover = if bar { None } else { self.at(x, y) };
        // While the button is held only the control it went down on reacts.
        if self.view.pressed.is_some() && hover != self.view.pressed {
            hover = None;
        }
        if (hover != self.view.hover) || (bar != self.view.bar_hover) {
            (self.view.hover, self.view.bar_hover) = (hover, bar);
            self.redraw();
        }
        unsafe {
            let mut t = TRACKMOUSEEVENT { cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE, hwndTrack: self.hwnd, dwHoverTime: 0 };
            TrackMouseEvent(&mut t);
        }
    }

    fn on_bar(&self, x: f32) -> bool {
        x >= WIDTH - 14.0 && self.view.thumb(self.view.page().height).is_some()
    }

    fn mouse_down(&mut self, x: f32, y: f32) {
        self.view.show_focus = false;
        if self.on_bar(x) {
            if let Some((top, h)) = self.view.thumb(self.view.page().height) {
                if y >= top && y < top + h {
                    self.view.drag = Some(y - top);
                } else {
                    self.scroll_by(if y < top { -1.0 } else { 1.0 } * (self.view.tall() - 60.0));
                }
            }
        } else {
            self.view.pressed = self.at(x, y);
            if self.view.pressed.is_some() {
                self.view.focus = self.view.pressed.clone();
            }
        }
        self.redraw();
    }

    fn mouse_up(&mut self, x: f32, y: f32, shift: bool) {
        self.view.drag = None;
        if let Some(id) = self.view.pressed.take() {
            if self.at(x, y).as_ref() == Some(&id) {
                self.act(&id, shift);
            }
        }
        self.redraw();
    }

    fn scroll_by(&mut self, by: f32) {
        self.view.scroll_to(self.view.scroll + by);
        self.redraw();
    }

    /// Returns false for keys that mean nothing here.
    fn key(&mut self, key: VIRTUAL_KEY, shift: bool, repeat: bool) -> bool {
        let page = self.view.page();
        let tall = self.view.tall();
        match key {
            VK_TAB => {
                self.view.focus = next_stop(&page, self.view.focus.as_ref(), shift);
                self.focus_shown();
            }
            VK_SPACE | VK_RETURN => {
                if let Some(id) = self.view.focus.clone().filter(|id| !repeat || matches!(id, Id::Low(_))) {
                    self.act(&id, shift);
                    self.focus_shown();
                }
            }
            VK_LEFT | VK_RIGHT | VK_UP | VK_DOWN => {
                let low = matches!(self.view.focus, Some(Id::Low(_)));
                // Up raises a number but goes back in a row of choices.
                let forward = key == VK_RIGHT || key == if low { VK_UP } else { VK_DOWN };
                match self.view.focus.as_ref().and_then(|f| neighbour(&page, f, forward)) {
                    Some(id) => {
                        self.view.focus = Some(id.clone());
                        self.act(&id, false);
                        self.focus_shown();
                    }
                    None if key == VK_UP || key == VK_DOWN => self.scroll_by(if key == VK_UP { -48.0 } else { 48.0 }),
                    None => return false,
                }
            }
            VK_PRIOR => self.scroll_by(60.0 - tall),
            VK_NEXT => self.scroll_by(tall - 60.0),
            VK_HOME => self.scroll_by(-page.height),
            VK_END => self.scroll_by(page.height),
            _ => return false,
        }
        true
    }

    fn focus_shown(&mut self) {
        self.view.show_focus = true;
        if let Some(id) = self.view.focus.clone() {
            self.view.show_control(&id);
        }
        self.redraw();
    }

    fn paint(&self) {
        unsafe {
            let mut ps: PAINTSTRUCT = std::mem::zeroed();
            let dc = BeginPaint(self.hwnd, &mut ps);
            let c = self.view.draw();
            let mut bmi: BITMAPINFO = std::mem::zeroed();
            bmi.bmiHeader.biSize = std::mem::size_of::<BITMAPINFOHEADER>() as u32;
            bmi.bmiHeader.biWidth = c.w as i32;
            bmi.bmiHeader.biHeight = -(c.h as i32);
            bmi.bmiHeader.biPlanes = 1;
            bmi.bmiHeader.biBitCount = 32;
            bmi.bmiHeader.biCompression = BI_RGB as u32;
            SetDIBitsToDevice(dc, 0, 0, c.w as u32, c.h as u32, 0, 0, 0, c.h as u32, c.px.as_ptr() as *const _, &bmi, DIB_RGB_COLORS);
            EndPaint(self.hwnd, &ps);
        }
    }
}

fn wheel_lines() -> f32 {
    let mut lines = 3u32;
    unsafe { SystemParametersInfoW(SPI_GETWHEELSCROLLLINES, 0, &mut lines as *mut u32 as *mut _, 0) };
    // u32::MAX stands for a page.
    lines.min(25) as f32
}

unsafe extern "system" fn on_message(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let word = |i: u32| (lp >> (16 * i)) as i16 as i32;
    let shift = || GetKeyState(VK_SHIFT as i32) < 0;
    let spot = |p: &Panel| (word(0) as f32 / p.view.scale, word(1) as f32 / p.view.scale);
    match msg {
        WM_PAINT => {
            if with(|p| p.paint()).is_none() {
                return DefWindowProcW(hwnd, msg, wp, lp);
            }
        }
        WM_ERASEBKGND => return 1,
        WM_SIZE => {
            with(|p| {
                if wp != SIZE_MINIMIZED as usize {
                    p.view.size = (word(0).max(1) as usize, word(1).max(1) as usize);
                    p.view.scroll_to(p.view.scroll);
                    p.redraw();
                }
            });
        }
        WM_GETMINMAXINFO => {
            // Only the height can be changed, and never past the work area.
            let dpi = GetDpiForWindow(hwnd).max(96);
            let info = &mut *(lp as *mut MINMAXINFO);
            let work = work_area(hwnd);
            let (w, low) = outer(320.0, dpi);
            let high = work.bottom - work.top;
            info.ptMinTrackSize = POINT { x: w, y: low.min(high) };
            info.ptMaxTrackSize = POINT { x: w, y: high };
        }
        WM_DPICHANGED => {
            let dpi = (wp & 0xFFFF) as u32;
            let to = *(lp as *const RECT);
            if let Some(tall) = with(|p| { let tall = p.view.tall(); p.view.scale = dpi as f32 / 96.0; tall }) {
                let (w, h) = outer(tall, dpi);
                let work = work_area(hwnd);
                SetWindowPos(hwnd, std::ptr::null_mut(), to.left, to.top, w, h.min(work.bottom - work.top), SWP_NOZORDER | SWP_NOACTIVATE);
                with(|p| p.redraw());
            }
        }
        WM_SETTINGCHANGE | WM_THEMECHANGED => {
            let (light, taskbar) = (is_light("AppsUseLightTheme"), crate::light_taskbar());
            if with(|p| { (p.view.light, p.view.light_taskbar) = (light, taskbar); p.redraw() }).is_some() {
                title_bar(hwnd, light);
            }
        }
        WM_MOUSEMOVE => drop(with(|p| { let (x, y) = spot(p); p.mouse_moved(x, y) })),
        WM_MOUSELEAVE => drop(with(|p| { (p.view.hover, p.view.bar_hover) = (None, false); p.redraw() })),
        WM_LBUTTONDOWN => {
            SetCapture(hwnd);
            with(|p| { let (x, y) = spot(p); p.mouse_down(x, y) });
        }
        WM_LBUTTONUP => {
            with(|p| { let (x, y) = spot(p); p.mouse_up(x, y, shift()); p.mouse_moved(x, y) });
            ReleaseCapture();
        }
        WM_CAPTURECHANGED => drop(with(|p| { (p.view.pressed, p.view.drag) = (None, None); p.redraw() })),
        WM_RBUTTONUP => {
            with(|p| {
                let (x, y) = spot(p);
                if let Some(id @ Id::Picture(_)) = p.at(x, y) {
                    p.act(&id, true);
                }
            });
        }
        WM_MOUSEWHEEL => {
            let mut at = POINT { x: word(0), y: word(1) };
            ScreenToClient(hwnd, &mut at);
            with(|p| {
                p.scroll_by(-((wp >> 16) as i16 as f32) / 120.0 * wheel_lines() * 24.0);
                p.mouse_moved(at.x as f32 / p.view.scale, at.y as f32 / p.view.scale);
            });
        }
        WM_KEYDOWN => {
            if wp as u16 == VK_ESCAPE {
                DestroyWindow(hwnd);
            } else if with(|p| p.key(wp as u16, shift(), lp & (1 << 30) != 0)) != Some(true) {
                return DefWindowProcW(hwnd, msg, wp, lp);
            }
        }
        // The ring goes away with the keyboard, and comes back at the next key.
        WM_KILLFOCUS => drop(with(|p| { p.view.show_focus = false; p.redraw() })),
        WM_DESTROY => {
            drop(PANEL.with(|p| p.borrow_mut().take()));
            // What this window needed is not needed again soon, so give the memory back.
            SetProcessWorkingSetSize(GetCurrentProcess(), usize::MAX, usize::MAX);
        }
        _ => return DefWindowProcW(hwnd, msg, wp, lp),
    }
    0
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    const EXTRA: Extra = Extra { starts_with_windows: true, version: "1.1.0" };

    fn dev(id: &str, name: &str, kind: Kind, charge: Charge) -> Device {
        Device { id: id.into(), name: name.into(), kind, charge, charging: false, asleep: None }
    }

    fn six() -> Vec<Device> {
        use Charge::*;
        let mut d = vec![
            dev("a", "SteelSeries Arctis Nova 7", Kind::Headset, Percent(82)),
            dev("b", "Logitech PRO X2 SUPERSTRIKE", Kind::Mouse, Percent(54)),
            dev("sony:c", "DualSense controller", Kind::Controller, Percent(35)),
            dev("d", "Logitech MX Keys", Kind::Keyboard, Percent(100)),
            dev("e", "Xbox controller", Kind::Controller, Step(2)),
            dev("f", "Surface Pen", Kind::Pen, Percent(8)),
        ];
        d[1].charging = true;
        d[3].asleep = Some(Instant::now());
        d
    }

    fn long() -> Vec<Device> {
        let mut d = vec![
            dev("a", "Razer DeathAdder V3 HyperSpeed Wireless Edition", Kind::Mouse, Charge::Percent(100)),
            dev("b", "ワイヤレス ヘッドホン とても長い名前のデバイス WH-1000XM5", Kind::Headset, Charge::Percent(12)),
            dev("bluetooth:c", "WWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWW", Kind::Headset, Charge::Step(0)),
        ];
        d[0].charging = true;
        d
    }

    fn overlap(a: Rect, b: Rect) -> bool {
        a[0] < b[0] + b[2] - 0.01 && b[0] < a[0] + a[2] - 0.01 && a[1] < b[1] + b[3] - 0.01 && b[1] < a[1] + a[3] - 0.01
    }

    #[test]
    fn everything_fits_and_nothing_overlaps() {
        for place in [Place::Taskbar, Place::Tray, Place::Hidden] {
            for devices in [vec![], six(), long()] {
                let mut set = Settings { place, ..Default::default() };
                set.hidden.insert("gone".into(), "Old mouse".into());
                let p = layout(&set, &devices, &EXTRA);
                for (i, c) in p.controls.iter().enumerate() {
                    for r in [c.rect, c.hit] {
                        assert!(r[0] >= 0.0 && r[1] >= 0.0 && r[0] + r[2] <= WIDTH && r[1] + r[3] <= p.height, "{c:?}");
                    }
                    for o in &p.controls[i + 1..] {
                        assert!(c.id != o.id && !overlap(c.hit, o.hit) && !overlap(c.rect, o.rect), "{c:?} {o:?}");
                    }
                }
                for (i, c) in p.cards.iter().enumerate() {
                    assert!(!p.cards[i + 1..].iter().any(|o| overlap(*c, *o)));
                }
                assert!(p.labels.iter().all(|l| l.y < p.height && !l.text.contains('\u{2014}')));
            }
        }
    }

    /// Only names of devices may be cut off.
    #[test]
    fn our_own_text_has_room() {
        let mut fonts = Fonts::new();
        for s in [1.0f32, 1.25, 1.5, 2.0] {
            for place in [Place::Taskbar, Place::Tray, Place::Hidden] {
                let p = layout(&Settings { place, ..Default::default() }, &[], &EXTRA);
                for l in p.labels.iter().filter(|l| l.room > 0.0) {
                    let (px, weight) = match l.style { Style::Muted => (12.0, 400), Style::Heading => (14.0, 600), _ => (14.0, 400) };
                    assert!(fonts.text(&l.text, px * s, weight).w as f32 <= l.room * s, "{} at {s}", l.text);
                }
                for c in &p.controls {
                    let (text, px, pad) = match c.face { Face::Segment(t, _) => (t, 13.0, 6.0), Face::Button(t) => (t, 14.0, 12.0), _ => continue };
                    assert!(fonts.text(text, px * s, 400).w as f32 <= (c.rect[2] - pad) * s, "{text} at {s}");
                }
            }
        }
    }

    #[test]
    fn hidden_devices_stay_listed() {
        let (mut set, devices, mut extra) = (Settings::default(), six(), EXTRA);
        let b = Id::Visible("b".into());
        assert_eq!(act(&b, false, &mut set, &devices, &mut extra), Some(CHANGED));
        assert_eq!(set.hidden["b"], "Logitech PRO X2 SUPERSTRIKE");
        assert_eq!(rows(&set, &devices).len(), 6);
        let away = rows(&set, &[]);
        assert_eq!((away.len(), away[0].name, away[0].icon, away[0].shown), (1, "Logitech PRO X2 SUPERSTRIKE", Icon::Mouse, false));
        let mut again = set.clone();
        assert_eq!(act(&b, false, &mut again, &[], &mut extra), Some(CHANGED));
        assert!(again.hidden.is_empty() && rows(&again, &[]).is_empty());
        act(&b, false, &mut set, &devices, &mut extra);
        assert_eq!(set, Settings::default());
    }

    #[test]
    fn pictures_go_round_both_ways() {
        let (mut set, devices, mut extra) = (Settings::default(), six(), EXTRA);
        let b = Id::Picture("b".into());
        act(&b, true, &mut set, &devices, &mut extra);
        assert_eq!(set.icons["b"], Icon::Battery);
        act(&b, false, &mut set, &devices, &mut extra);
        assert!(set.icons.is_empty());
        for _ in Icon::ALL {
            assert_eq!(act(&b, false, &mut set, &devices, &mut extra), Some(CHANGED));
        }
        assert!(set.icons.is_empty());
    }

    #[test]
    fn low_steps_and_stops() {
        let (mut set, mut extra) = (Settings { low: 17, ..Default::default() }, EXTRA);
        let mut go = |up| (act(&Id::Low(up), false, &mut set, &[], &mut extra), set.low).1;
        assert_eq!((go(true), go(true), go(true), go(true), go(true)), (20, 25, 30, 30, 30));
        assert_eq!((go(false), go(false), go(false), go(false), go(false), go(false)), (25, 20, 15, 10, 5, 5));
        set.low = 17;
        act(&Id::Low(false), false, &mut set, &[], &mut extra);
        assert_eq!((set.low, act(&Id::Low(false), false, &mut Settings { low: 5, ..Default::default() }, &[], &mut extra)), (15, None));
    }

    #[test]
    fn every_action_reports() {
        let (mut set, mut extra) = (Settings { ..Default::default() }, EXTRA);
        let mut go = |id: Id| act(&id, false, &mut set, &[], &mut extra);
        assert_eq!(go(Id::Place(Place::Taskbar)), None); // already there
        assert_eq!(go(Id::Place(Place::Tray)), Some(CHANGED));
        assert_eq!(go(Id::Place(Place::Hidden)), Some(CHANGED));
        assert_eq!(go(Id::Startup), Some(STARTUP_TOGGLED));
        assert_eq!(go(Id::Refresh), Some(REFRESH));
        for id in [Id::Show(Show::Icon), Id::Size(120), Id::Gap(3), Id::Colour(Some(0)), Id::Notify, Id::Names, Id::PlayStation] {
            assert_eq!(go(id), Some(CHANGED));
        }
        assert!(!extra.starts_with_windows && set.before_hiding == Place::Tray && set.playstation_bluetooth);
    }

    #[test]
    fn tab_visits_each_group_once_and_comes_back() {
        let p = layout(&Settings { colour: Some(0x123456), ..Default::default() }, &six(), &EXTRA);
        for back in [false, true] {
            let mut seen = vec![next_stop(&p, None, back).unwrap()];
            loop {
                let next = next_stop(&p, seen.last(), back).unwrap();
                if next == seen[0] {
                    break;
                }
                assert!(!seen.contains(&next));
                seen.push(next);
            }
            // Place, show, size, spacing, colour, two steps, notify, two per device, three switches, refresh.
            assert_eq!(seen.len(), 8 + 12 + 4);
        }
        assert_eq!(next_stop(&p, Some(&Id::Place(Place::Hidden)), false), Some(Id::Show(Show::Both)));
    }

    #[test]
    fn arrows_stay_in_their_group() {
        let p = layout(&Settings::default(), &[], &EXTRA);
        assert_eq!(neighbour(&p, &Id::Place(Place::Taskbar), true), Some(Id::Place(Place::Tray)));
        assert_eq!(neighbour(&p, &Id::Place(Place::Taskbar), false), Some(Id::Place(Place::Hidden)));
        assert_eq!(neighbour(&p, &Id::Low(true), false), Some(Id::Low(false)));
        assert_eq!(neighbour(&p, &Id::Notify, true), None);
    }

    fn view(set: Settings, devices: Vec<Device>, light: bool, scale: f32, height: Option<f32>) -> View {
        let tall = height.unwrap_or(layout(&set, &devices, &EXTRA).height);
        View {
            set, devices, extra: EXTRA, light, light_taskbar: light, scale, size: ((WIDTH * scale) as usize, (tall * scale).round() as usize), scroll: 0.0,
            hover: None, pressed: None, focus: None, show_focus: false, bar_hover: false, drag: None,
        }
    }

    #[test]
    fn scrolling_stays_on_the_page() {
        let mut v = view(Settings::default(), six(), false, 1.0, Some(680.0));
        let height = v.page().height;
        v.scroll_to(1e9);
        assert_eq!(v.scroll, height - 680.0);
        let (y, h) = v.thumb(height).unwrap();
        assert!((y + h - 676.0).abs() < 0.01);
        v.show_control(&Id::Place(Place::Taskbar));
        assert!(v.scroll < 80.0);
        v.scroll_to(-5.0);
        assert_eq!(v.scroll, 0.0);
        assert!(view(Settings::default(), six(), false, 1.0, None).thumb(height).is_none());
    }

    /// `cargo test --release speed -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn speed() {
        for scale in [1.0, 1.5, 2.0] {
            let v = view(Settings::default(), six(), false, scale, Some(HEIGHT));
            let start = Instant::now();
            for _ in 0..20 {
                v.draw();
            }
            println!("{scale}x: {:?} for one drawing", start.elapsed() / 20);
        }
    }

    /// `cargo test --features shots pictures` with SHOTS set to a folder.
    #[cfg(feature = "shots")]
    #[test]
    fn pictures() {
        let dir = std::path::PathBuf::from(std::env::var("SHOTS").unwrap_or("shots".into()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut hidden = Settings { low: 30, ..Default::default() };
        hidden.move_to(Place::Hidden);
        hidden.hidden.insert("gone".into(), "WH-1000XM5".into());
        let moved = Settings { colour: Some(0x8CE99A), show: Show::Icon, notify: true, ..Default::default() };
        let mut some = Settings { place: Place::Tray, names_on_hover: true, ..Default::default() };
        some.hidden.insert("d".into(), "Logitech MX Keys".into());
        let large = Settings { size: 120, gap: 12, ..Default::default() };
        for light in [false, true] {
            for scale in [1.0, 1.5, 2.0] {
                let save = |name: &str, v: View| {
                    let c = v.draw();
                    let file = dir.join(format!("panel-{name}-{}-{scale}x.png", if light { "light" } else { "dark" }));
                    render::save_on(&[(&c, 0, 0)], c.w, c.h, [0, 0], &file).unwrap();
                };
                save("none", view(moved.clone(), vec![], light, scale, None));
                save("one", view(Settings::default(), six()[..1].to_vec(), light, scale, None));
                save("six", view(large.clone(), six(), light, scale, None));
                save("tray", view(some.clone(), six(), light, scale, None));
                save("long", view(Settings::default(), long(), light, scale, None));
                save("hidden", view(hidden.clone(), six()[..2].to_vec(), light, scale, None));
                let mut v = view(Settings::default(), six(), light, scale, Some(HEIGHT));
                (v.hover, v.focus, v.show_focus) = (Some(Id::Picture("a".into())), Some(Id::Notify), true);
                v.scroll_to(260.0);
                save("window", v);
                let mut v = view(Settings::default(), six(), light, scale, Some(HEIGHT));
                (v.hover, v.focus, v.show_focus, v.bar_hover) = (Some(Id::Colour(Some(0x7CC0FF))), Some(Id::Show(Show::Both)), true, true);
                save("states", v);
            }
        }
    }

    /// Opens the real window for a moment without taking focus: `cargo test -- --ignored real_window`.
    #[test]
    #[ignore]
    fn real_window() {
        unsafe {
            SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
            assert!(create(std::ptr::null_mut(), WM_APP, &Settings::default(), &six(), EXTRA));
            let hwnd = with(|p| p.hwnd).unwrap();
            let before = GetForegroundWindow();
            ShowWindow(hwnd, SW_SHOWNOACTIVATE);
            let pump = |ms: u64| {
                let start = Instant::now();
                let mut msg: MSG = std::mem::zeroed();
                while start.elapsed().as_millis() < ms as u128 {
                    while PeekMessageW(&mut msg, std::ptr::null_mut(), 0, 0, PM_REMOVE) != 0 {
                        DispatchMessageW(&msg);
                    }
                    std::thread::sleep(std::time::Duration::from_millis(10));
                }
            };
            pump(1500);
            let size = with(|p| (p.view.size, p.view.scale)).unwrap();
            let start = Instant::now();
            drop(with(|p| p.view.draw()));
            println!("inside {size:?}, one drawing took {:?}", start.elapsed());
            assert_eq!(size.0 .0, (WIDTH * size.1).round() as usize);
            #[cfg(feature = "shots")]
            {
                // The window as Windows shows it, with its title bar.
                let mut r: RECT = std::mem::zeroed();
                GetWindowRect(hwnd, &mut r);
                let (w, h) = ((r.right - r.left) as usize, (r.bottom - r.top) as usize);
                let dc = CreateCompatibleDC(std::ptr::null_mut());
                let (bmp, bits) = render::bitmap(dc, w, h);
                let old = SelectObject(dc, bmp as HGDIOBJ);
                windows_sys::Win32::Storage::Xps::PrintWindow(hwnd, dc, 2);
                let mut c = Canvas::new(w, h);
                std::ptr::copy_nonoverlapping(bits as *const [u8; 4], c.px.as_mut_ptr(), w * h);
                SelectObject(dc, old);
                DeleteObject(bmp as HGDIOBJ);
                DeleteDC(dc);
                let dir = std::path::PathBuf::from(std::env::var("SHOTS").unwrap_or("shots".into()));
                render::save_on(&[(&c, 0, 0)], w, h, [0, 0], &dir.join("panel-real.png")).unwrap();
            }
            // Keys and clicks as messages to this window only.
            for key in [VK_TAB, VK_RIGHT, VK_TAB, VK_DOWN, VK_END] {
                SendMessageW(hwnd, WM_KEYDOWN, key as usize, 0);
            }
            assert_eq!((settings().unwrap().place, settings().unwrap().show), (Place::Tray, Show::Icon));
            assert!(with(|p| p.view.scroll).unwrap() > 0.0);
            pump(300);
            assert!(GetForegroundWindow() != hwnd, "took focus from {before:?}");
            SendMessageW(hwnd, WM_KEYDOWN, VK_ESCAPE as usize, 0);
            assert!(!is_open() && settings().is_none() && IsWindow(hwnd) == 0);
        }
    }

    /// The headset tells that it charges but not how full it is.
    #[test]
    fn draws_a_device_without_a_level() {
        for place in [Place::Taskbar, Place::Tray] {
            let mut d = dev("a", "HyperX Cloud Alpha Wireless", Kind::Headset, Charge::Unknown);
            d.charging = true;
            view(Settings { place, ..Default::default() }, vec![d], false, 1.0, None).draw();
        }
    }

    #[test]
    fn random_keys_and_clicks() {
        // A handle no window has, so nothing on the screen is asked to do anything.
        let nobody = 0x7FFF_FFF0usize as HWND;
        assert_eq!(unsafe { IsWindow(nobody) }, 0);
        const KEYS: [VIRTUAL_KEY; 11] = [VK_TAB, VK_SPACE, VK_RETURN, VK_LEFT, VK_RIGHT, VK_UP, VK_DOWN, VK_PRIOR, VK_NEXT, VK_HOME, VK_END];
        let mut d = crate::Dice(4);
        for round in 0..30 {
            let devices = (0..d.below(8)).map(|i| d.device(i)).collect();
            let v = view(d.settings(), devices, d.yes(), 1.0 + (round % 4) as f32, Some(1.0 + d.below(900) as f32));
            let mut p = Panel { hwnd: nobody, owner: nobody, message: WM_APP, icons: [std::ptr::null_mut(); 2], view: v };
            for _ in 0..300 {
                let (x, y) = (d.below(520) as f32 - 20.0, d.below(1000) as f32 - 20.0);
                match d.below(8) {
                    0..=2 => drop(p.key(KEYS[d.below(11)], d.yes(), d.yes())),
                    3 => p.mouse_moved(x, y),
                    4 => p.mouse_down(x, y),
                    5 => p.mouse_up(x, y, d.yes()),
                    6 => {
                        p.view.devices = (0..d.below(12)).map(|i| d.device(i)).collect();
                        p.refresh();
                    }
                    _ => {
                        p.view.size.1 = d.below(900) + 1;
                        p.scroll_by(d.below(4000) as f32 - 2000.0);
                    }
                }
                let page = p.view.page();
                assert!(p.view.scroll >= 0.0 && p.view.scroll <= (page.height - p.view.tall()).max(0.0) + 0.01);
                assert!(p.view.focus.as_ref().is_none_or(|f| page.controls.iter().any(|c| c.id == *f)));
            }
            assert!(p.view.draw().px.iter().all(|p| p[3] == 255));
        }
    }
}
