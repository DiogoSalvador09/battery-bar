//! Draws the batteries: a small canvas, icons from bitmaps made by build.rs, text through GDI.

use crate::devices::Device;
use crate::settings::{Icon, Settings, Show};
use std::time::Duration;
use windows_sys::Win32::Foundation::RECT;
use windows_sys::Win32::Graphics::Gdi::*;

pub struct Canvas {
    pub w: usize,
    pub h: usize,
    /// Premultiplied BGRA, as Windows wants it.
    pub px: Vec<[u8; 4]>,
}

impl Canvas {
    pub fn new(w: usize, h: usize) -> Canvas {
        Canvas { w, h, px: vec![[0; 4]; w * h] }
    }

    pub fn blend(&mut self, x: isize, y: isize, rgb: Rgb, a: f32) {
        if a <= 0.0 || x < 0 || y < 0 || x as usize >= self.w || y as usize >= self.h {
            return;
        }
        let a = a.min(1.0);
        let d = &mut self.px[y as usize * self.w + x as usize];
        for (d, s) in d.iter_mut().zip([rgb[2], rgb[1], rgb[0], 1.0]) {
            *d = (s * a * 255.0 + *d as f32 * (1.0 - a) + 0.5) as u8;
        }
    }

    pub fn mask(&mut self, m: &Mask, x: f32, y: f32, rgb: Rgb, alpha: f32) {
        let (ox, oy) = (x.round() as isize, y.round() as isize);
        for ty in 0..m.h {
            for tx in 0..m.w {
                self.blend(ox + tx as isize, oy + ty as isize, rgb, m.cov[ty * m.w + tx] as f32 / 255.0 * alpha);
            }
        }
    }

    /// A soft dark edge under white ink, so it reads on bright see-through taskbars too.
    fn shade(&mut self, m: &Mask, x: f32, y: f32, alpha: f32) {
        for (dx, dy, a) in [(0.0, 1.0, 0.22), (-1.0, 0.0, 0.1), (1.0, 0.0, 0.1), (0.0, -1.0, 0.06), (0.0, 2.0, 0.08)] {
            self.mask(m, x.round() + dx, y.round() + dy, [0.0; 3], a * alpha);
        }
    }

    /// A rounded rectangle; `border` > 0 draws only a line of that width inside the edge.
    pub fn round_rect(&mut self, r: [f32; 4], radius: f32, border: f32, rgb: Rgb, alpha: f32) {
        let (x0, y0, x1, y1) = (r[0], r[1], r[0] + r[2], r[1] + r[3]);
        for y in ((y0 - 1.0) as isize).max(0)..=((y1 + 1.0) as isize).min(self.h as isize - 1) {
            for x in ((x0 - 1.0) as isize).max(0)..=((x1 + 1.0) as isize).min(self.w as isize - 1) {
                let d = distance(x as f32 + 0.5, y as f32 + 0.5, r, radius);
                let mut cov = (0.5 - d).clamp(0.0, 1.0);
                if border > 0.0 {
                    cov *= (d + border + 0.5).clamp(0.0, 1.0);
                }
                self.blend(x, y, rgb, cov * alpha);
            }
        }
    }
}

/// Distance to the edge of a rounded rectangle, negative inside.
fn distance(px: f32, py: f32, r: [f32; 4], radius: f32) -> f32 {
    let (hw, hh) = (r[2] / 2.0, r[3] / 2.0);
    let radius = radius.min(hw).min(hh);
    let qx = (px - r[0] - hw).abs() - (hw - radius);
    let qy = (py - r[1] - hh).abs() - (hh - radius);
    (qx.max(0.0).powi(2) + qy.max(0.0).powi(2)).sqrt() + qx.max(qy).min(0.0) - radius
}

pub type Rgb = [f32; 3];

pub const fn hex(v: u32) -> Rgb {
    [((v >> 16) & 255) as f32 / 255.0, ((v >> 8) & 255) as f32 / 255.0, (v & 255) as f32 / 255.0]
}

/// Whether ink of this colour needs a dark edge to be read.
fn is_light(c: Rgb) -> bool {
    0.3 * c[0] + 0.59 * c[1] + 0.11 * c[2] > 0.5
}

pub struct Theme {
    pub ink: Rgb,
    pub bolt: Rgb,
    pub card: Rgb,
    pub muted: Rgb,
    pub line: Rgb,
}

impl Theme {
    pub fn of(light: bool) -> &'static Theme {
        if light { &LIGHT } else { &DARK }
    }
}
const DARK: Theme = Theme { ink: hex(0xFFFFFF), bolt: hex(0x7CC0FF), card: hex(0x1C1C1E), muted: hex(0xA6A6AB), line: hex(0x3A3A3D) };
const LIGHT: Theme = Theme { ink: hex(0x1A1A1A), bolt: hex(0x0067C0), card: hex(0xFBFBFB), muted: hex(0x5F5F64), line: hex(0xD9D9DC) };
/// Low battery. White on this reads on any taskbar colour, which red text alone does not.
pub const LOW: Rgb = hex(0xD92D27);
const WHITE: Rgb = hex(0xFFFFFF);

/// A reading older than this is drawn faded.
const OLD: Duration = Duration::from_secs(30 * 60);

// ---------- masks: text and icons ----------

pub struct Mask {
    pub w: usize,
    pub h: usize,
    /// How much of each pixel is covered, 255 for all of it.
    pub cov: Vec<u8>,
}

impl Mask {
    /// First and last row with something in it.
    fn rows(&self) -> (usize, usize) {
        let ink = |y: &usize| self.cov[y * self.w..(y + 1) * self.w].iter().any(|c| *c > 63);
        ((0..self.h).find(ink).unwrap_or(0), (0..self.h).rev().find(ink).unwrap_or(self.h.saturating_sub(1)))
    }

    /// Cuts the empty columns off both sides, so narrow shapes keep the same distance to their number.
    pub fn trim(self) -> Mask {
        let ink = |x: &usize| (0..self.h).any(|y| self.cov[y * self.w + x] > 5);
        let (Some(a), Some(b)) = ((0..self.w).find(ink), (0..self.w).rev().find(ink)) else { return self };
        let cov = self.cov.chunks_exact(self.w).flat_map(|row| &row[a..=b]).copied().collect();
        Mask { w: b + 1 - a, h: self.h, cov }
    }
}

/// The fonts used while drawing one picture, each made once.
pub struct Fonts {
    dc: HDC,
    made: Vec<(i32, i32, HFONT)>,
}

impl Drop for Fonts {
    fn drop(&mut self) {
        unsafe {
            // Deleting the device context lets go of the font that is still selected in it.
            DeleteDC(self.dc);
            for f in &self.made {
                DeleteObject(f.2 as HGDIOBJ);
            }
        }
    }
}

impl Fonts {
    pub fn new() -> Fonts {
        Fonts { dc: unsafe { CreateCompatibleDC(std::ptr::null_mut()) }, made: Vec::new() }
    }

    fn select(&mut self, px: f32, weight: i32) {
        // Windows 11 draws its clock in this face; Windows 10 falls back to Segoe UI.
        const FACES: [&str; 2] = ["Segoe UI Variable Text", "Segoe UI"];
        let px = px.round() as i32;
        if let Some(f) = self.made.iter().find(|f| (f.0, f.1) == (px, weight)) {
            unsafe { SelectObject(self.dc, f.2 as HGDIOBJ) };
            return;
        }
        for face in FACES {
            unsafe {
                let name: Vec<u16> = face.encode_utf16().chain(std::iter::once(0)).collect();
                let font = CreateFontW(
                    -px, 0, 0, 0, weight, 0, 0, 0, DEFAULT_CHARSET as u32, OUT_TT_PRECIS as u32,
                    CLIP_DEFAULT_PRECIS as u32, ANTIALIASED_QUALITY as u32, (DEFAULT_PITCH | FF_SWISS) as u32, name.as_ptr(),
                );
                let old = SelectObject(self.dc, font as HGDIOBJ);
                let mut got = [0u16; 64];
                let n = GetTextFaceW(self.dc, 64, got.as_mut_ptr()).max(1) as usize;
                if face == FACES[1] || String::from_utf16_lossy(&got[..n]).trim_end_matches('\0').starts_with(face) {
                    self.made.push((px, weight, font));
                    return;
                }
                SelectObject(self.dc, old);
                DeleteObject(font as HGDIOBJ);
            }
        }
    }

    /// One line of text in any script.
    pub fn text(&mut self, s: &str, px: f32, weight: i32) -> Mask {
        self.select(px, weight);
        // DrawTextW reads the first character even when told there are none, so there has to be one.
        let s: Vec<u16> = s.encode_utf16().chain(std::iter::once(0)).collect();
        let line = |rc: &mut RECT, how| unsafe { DrawTextW(self.dc, s.as_ptr(), s.len() as i32 - 1, rc, how | DT_SINGLELINE | DT_NOPREFIX) };
        let mut rc = RECT { left: 0, top: 0, right: 0, bottom: 0 };
        line(&mut rc, DT_CALCRECT);
        self.cover(rc.right, rc.bottom, |w, h| {
            line(&mut RECT { left: 1, top: 0, right: w, bottom: h }, 0);
        })
    }

    /// Digits and plain Latin words. Looks the same as `text`, but does not make Windows load its
    /// text shaping libraries, which cost more memory than all the rest of the drawing.
    pub fn plain(&mut self, s: &str, px: f32, weight: i32) -> Mask {
        self.select(px, weight);
        let s: Vec<u16> = s.encode_utf16().collect();
        unsafe {
            let mut tm: TEXTMETRICW = std::mem::zeroed();
            GetTextMetricsW(self.dc, &mut tm);
            let mut width = 0;
            for c in &s {
                let mut w = 0;
                GetCharWidth32W(self.dc, *c as u32, *c as u32, &mut w);
                width += w;
            }
            self.cover(width, tm.tmHeight, |_, _| {
                ExtTextOutW(self.dc, 1, 0, ETO_IGNORELANGUAGE, std::ptr::null(), s.as_ptr(), s.len() as u32, std::ptr::null());
            })
        }
    }

    /// Runs `draw` on a black bitmap with room for the text, and reads back what it covered.
    fn cover(&self, w: i32, h: i32, draw: impl Fn(i32, i32)) -> Mask {
        let (w, h) = ((w.max(1) + 2) as usize, h.max(1) as usize);
        let mut cov = vec![0; w * h];
        unsafe {
            let (bmp, bits) = bitmap(self.dc, w, h);
            if !bits.is_null() {
                let old = SelectObject(self.dc, bmp as HGDIOBJ);
                SetBkMode(self.dc, TRANSPARENT as i32);
                SetTextColor(self.dc, 0x00FF_FFFF);
                draw(w as i32, h as i32);
                GdiFlush();
                cov = std::slice::from_raw_parts(bits, w * h * 4).chunks_exact(4).map(|p| p[1]).collect();
                SelectObject(self.dc, old);
                DeleteObject(bmp as HGDIOBJ);
            }
        }
        Mask { w, h, cov }
    }

    /// Shortens text to fit, with "…".
    pub fn fit(&mut self, s: &str, px: f32, weight: i32, max: usize) -> Mask {
        // Longer than any real name; a damaged settings file could hold megabytes.
        const MOST: usize = 300;
        let all: Vec<char> = s.chars().take(MOST + 1).collect();
        if all.len() <= MOST {
            let m = self.text(s, px, weight);
            if m.w <= max {
                return m;
            }
        }
        // Halving, because every try is a drawing of its own.
        let (mut fits, mut keep, mut most) = (None, 0, all.len().saturating_sub(1));
        while keep < most {
            let n = (keep + most).div_ceil(2);
            let m = self.text(&format!("{}…", all[..n].iter().collect::<String>().trim_end()), px, weight);
            if m.w <= max {
                (fits, keep) = (Some(m), n);
            } else {
                most = n - 1;
            }
        }
        fits.unwrap_or_else(|| self.text("…", px, weight))
    }
}

/// One line of text on its own. To draw several, keep a `Fonts`.
#[allow(dead_code)] // for the settings window
pub fn text(s: &str, px: f32, weight: i32) -> Mask {
    Fonts::new().text(s, px, weight)
}

/// A 32-bit top-down bitmap and its pixels.
pub fn bitmap(dc: HDC, w: usize, h: usize) -> (HBITMAP, *mut u8) {
    unsafe {
        let mut bmi: BITMAPINFO = std::mem::zeroed();
        bmi.bmiHeader.biSize = std::mem::size_of::<BITMAPINFOHEADER>() as u32;
        bmi.bmiHeader.biWidth = w as i32;
        bmi.bmiHeader.biHeight = -(h as i32);
        bmi.bmiHeader.biPlanes = 1;
        bmi.bmiHeader.biBitCount = 32;
        bmi.bmiHeader.biCompression = BI_RGB as u32;
        let mut bits: *mut core::ffi::c_void = std::ptr::null_mut();
        let bmp = CreateDIBSection(dc, &bmi, DIB_RGB_COLORS, &mut bits, std::ptr::null_mut(), 0);
        (bmp, bits as *mut u8)
    }
}

mod art {
    include!(concat!(env!("OUT_DIR"), "/icons.rs"));
}

/// An icon in a square of `px` pixels.
pub fn icon(i: Icon, px: f32) -> Mask {
    shrink(match i {
        Icon::Mouse => &art::MOUSE,
        Icon::Headset => &art::HEADSET,
        Icon::Headphones => &art::HEADPHONES,
        Icon::Earbuds => &art::EARBUDS,
        Icon::DualSense => &art::DUALSENSE,
        Icon::Xbox => &art::XBOX,
        Icon::Keyboard => &art::KEYBOARD,
        Icon::Phone => &art::PHONE,
        Icon::Pen => &art::PEN,
        Icon::Battery => &art::BATTERY,
    }, px)
}

/// The charging sign.
pub fn bolt(px: f32) -> Mask {
    shrink(&art::BOLT, px)
}

/// Scales a one-bit picture to `px` pixels; each pixel is the exact share of its area that is set.
fn shrink(bits: &[u8], px: f32) -> Mask {
    use art::SIDE;
    let n = px.round().max(1.0) as usize;
    // In units of 1 / (n * SIDE), so both pixel grids fall on whole numbers.
    let span = |o: usize| o * SIDE / n..((o + 1) * SIDE).div_ceil(n);
    let shared = |i: usize, o: usize| ((i + 1) * n).min((o + 1) * SIDE) - (i * n).max(o * SIDE);
    let mut cov = Vec::with_capacity(n * n);
    for y in 0..n {
        for x in 0..n {
            let mut sum = 0;
            for sy in span(y) {
                let row: usize = span(x).filter(|sx| bits[(sy * SIDE + sx) / 8] & (128 >> (sx % 8)) != 0).map(|sx| shared(sx, x)).sum();
                sum += row * shared(sy, y);
            }
            cov.push(((sum * 255 + SIDE * SIDE / 2) / (SIDE * SIDE)) as u8);
        }
    }
    Mask { w: n, h: n, cov }
}

// ---------- the taskbar strip ----------

/// How much of an entry is shown while it slides in or out, 0 to 1.
pub struct Item<'a> {
    pub device: &'a Device,
    pub shown: f32,
}

pub struct Look<'a> {
    pub settings: &'a Settings,
    pub scale: f32,
    /// Height of the taskbar in pixels.
    pub height: usize,
    pub light: bool,
    pub hover: bool,
}

fn faded(d: &Device) -> bool {
    d.asleep.is_some_and(|t| t.elapsed() > OLD)
}

/// Whether to show it in red.
pub fn is_low(d: &Device, set: &Settings) -> bool {
    !d.charging && d.charge.is_low(set.low)
}

/// Middle of a mask's ink, so digits and icons line up by eye and not by font metrics.
fn centred(m: &Mask, h: usize) -> f32 {
    let (a, b) = m.rows();
    (h as f32 - (b + 1 - a) as f32) / 2.0 - a as f32
}

/// Height of the red pill at 100%; nothing in the strip is taller.
const PILL: f32 = 24.0;

pub fn strip(items: &[Item], look: &Look) -> Canvas {
    let (s, set) = (look.scale, look.settings);
    let th = Theme::of(look.light);
    let ink = set.colour.map_or(th.ink, hex);
    // Everything that has a size to pick, never taller than the taskbar.
    let k = (s * set.size as f32 / 100.0).min(look.height as f32 / PILL);
    struct Mark {
        mask: Mask,
        /// Space before it, when it is not the first.
        gap: f32,
        y: f32,
        ink: Rgb,
    }
    struct Part {
        marks: Vec<Mark>,
        pad: f32,
        width: f32,
        low: bool,
        alpha: f32,
    }
    let mut fonts = Fonts::new();
    // Digits line up on the height of "0", so numbers never jump up or down as they change.
    let baseline = centred(&fonts.plain("0", 12.0 * k, 400), look.height);
    let middle = |m: &Mask| (look.height as f32 - m.h as f32) / 2.0;
    let part = |marks: Vec<Mark>, low: bool, shown: f32, alpha: f32| {
        // The pill needs some room around its number, also when the rest is packed tightly.
        let pad = if low { set.gap.max(7) } else { set.gap } as f32 * s;
        let inside: f32 = marks.iter().enumerate().map(|(i, m)| m.mask.w as f32 + if i > 0 { m.gap } else { 0.0 }).sum();
        Part { marks, pad, width: (inside + 2.0 * pad) * shown, low, alpha: alpha * shown }
    };
    let picture = |i: Icon, ink: Rgb| {
        let mask = icon(i, 20.0 * k).trim();
        Mark { y: middle(&mask), mask, gap: 0.0, ink }
    };
    let mut parts: Vec<Part> = items
        .iter()
        .map(|i| {
            let d = i.device;
            let low = is_low(d, set);
            let (ink, bolt_ink) = if low { (WHITE, WHITE) } else { (ink, th.bolt) };
            let level = d.charge.text();
            let mut marks = Vec::new();
            // Something has to stand for a device that does not tell its level.
            if set.show != Show::Number || level.is_empty() {
                marks.push(picture(set.icon(&d.id, &d.name, d.kind), ink));
            }
            if d.charging {
                let mask = bolt(13.0 * k).trim();
                marks.push(Mark { y: middle(&mask), mask, gap: 5.0 * k, ink: bolt_ink });
            }
            if set.show != Show::Icon && !level.is_empty() {
                let mask = fonts.plain(&level, 12.0 * k, if low { 600 } else { 400 });
                marks.push(Mark { mask, gap: if d.charging { 2.0 } else { 5.0 } * k, y: baseline, ink });
            }
            part(marks, low, i.shown * i.shown * (3.0 - 2.0 * i.shown), if faded(d) { 0.65 } else { 1.0 })
        })
        .collect();
    if parts.is_empty() {
        parts.push(part(vec![picture(Icon::Battery, ink)], false, 1.0, 1.0));
    }
    let total: f32 = parts.iter().map(|p| p.width).sum();
    let mut c = Canvas::new(total.ceil().max(1.0) as usize, look.height);
    // Almost invisible, but enough for Windows to give us the mouse between the icons too.
    c.px.fill([0, 0, 0, 1]);
    let box_h = (26.0 * s).max(PILL * k + 2.0 * s).min(look.height as f32 - 4.0);
    let box_y = ((look.height as f32 - box_h) / 2.0).round();
    if look.hover {
        c.round_rect([0.0, box_y, c.w as f32, box_h], 5.0 * s, 0.0, th.ink, 0.10);
    }
    let mut x = 0.0;
    for p in &parts {
        if p.low {
            let (h, out) = (PILL * k, p.pad - 5.0 * s);
            c.round_rect([x + out, ((look.height as f32 - h) / 2.0).round(), (p.width - 2.0 * out).max(0.0), h], h / 2.0, 0.0, LOW, p.alpha);
        }
        let mut at = x + p.pad;
        for (i, m) in p.marks.iter().enumerate() {
            at += if i > 0 { m.gap } else { 0.0 };
            if is_light(m.ink) && !p.low {
                c.shade(&m.mask, at, m.y, p.alpha);
            }
            c.mask(&m.mask, at, m.y, m.ink, p.alpha);
            at += m.mask.w as f32;
        }
        x += p.width;
    }
    c
}

// ---------- the card on hover ----------

fn note(d: &Device, low: bool) -> Option<String> {
    if let Some(t) = d.asleep {
        let min = t.elapsed().as_secs() / 60;
        return match min {
            0..=4 => None,
            5..=59 => Some(format!("Asleep, read {min} min ago")),
            60..=119 => Some("Asleep, read 1 hour ago".into()),
            _ => Some(format!("Asleep, read {} hours ago", min / 60)),
        };
    }
    if d.charging {
        return Some("Charging".into());
    }
    low.then(|| "Charge it soon".into())
}

/// Margin around the card for its shadow, in unscaled pixels.
pub const CARD_MARGIN: f32 = 16.0;

pub fn card(devices: &[&Device], set: &Settings, s: f32, light: bool) -> Canvas {
    let th = Theme::of(light);
    let mut fonts = Fonts::new();
    let (m, pad, row, icon_w) = (CARD_MARGIN * s, 14.0 * s, 44.0 * s, 26.0 * s);
    // As wide as the longest name needs, within reason. 132 is the rest of a row.
    let longest = devices.iter().map(|d| fonts.text(&d.name, 13.0 * s, 400).w).max().unwrap_or(0) as f32;
    let w = (longest + 132.0 * s).clamp(264.0 * s, 380.0 * s).ceil();
    let rows = devices.len().max(1) as f32;
    let h = row * rows + 12.0 * s;
    let mut c = Canvas::new((w + 2.0 * m).ceil() as usize, (h + 2.0 * m).ceil() as usize);
    let body = [m, m, w, h];
    for y in 0..c.h {
        for x in 0..c.w {
            let d = distance(x as f32 + 0.5, y as f32 + 0.5 - 3.0 * s, body, 9.0 * s);
            let a = if light { 0.16 } else { 0.34 } * (1.0 - d.max(0.0) / (m - 3.0 * s)).clamp(0.0, 1.0).powi(2);
            c.blend(x as isize, y as isize, [0.0; 3], a);
        }
    }
    c.round_rect(body, 9.0 * s, 0.0, th.card, 1.0);
    c.round_rect(body, 9.0 * s, 1.0, th.line, 1.0);
    if devices.is_empty() {
        let a = fonts.text("No wireless devices yet", 13.0 * s, 400);
        let b = fonts.text("Turn one on, or move your mouse to wake it", 11.0 * s, 400);
        c.mask(&a, m + pad, m + h / 2.0 - a.h as f32, th.ink, 1.0);
        c.mask(&b, m + pad, m + h / 2.0, th.muted, 1.0);
        return c;
    }
    let (number, letter) = (fonts.plain("0", 16.0 * s, 600), fonts.text("H", 13.0 * s, 400));
    for (i, d) in devices.iter().enumerate() {
        let y = m + 6.0 * s + row * i as f32;
        let low = is_low(d, set);
        let alpha = if faded(d) { 0.65 } else { 1.0 };
        let g = icon(set.icon(&d.id, &d.name, d.kind), icon_w).trim();
        c.mask(&g, m + pad + (icon_w - g.w as f32) / 2.0, y + (row - g.h as f32) / 2.0, th.ink, alpha);
        let mut right = m + w - pad;
        let level = d.charge.text();
        if !level.is_empty() {
            let level = fonts.plain(&level, 16.0 * s, 600);
            right -= level.w as f32;
            if low {
                let h = 24.0 * s;
                c.round_rect([right - 7.0 * s, y + (row - h) / 2.0, level.w as f32 + 14.0 * s, h], h / 2.0, 0.0, LOW, alpha);
            }
            c.mask(&level, right, y + centred(&number, row as usize), if low { WHITE } else { th.ink }, alpha);
            right -= 5.0 * s;
        }
        if d.charging {
            let b = bolt(17.0 * s).trim();
            right -= b.w as f32;
            c.mask(&b, right, y + (row - b.h as f32) / 2.0, th.bolt, 1.0);
        }
        let x = m + pad + icon_w + 12.0 * s;
        let room = (right - x - 10.0 * s).max(20.0) as usize;
        let name = fonts.fit(&d.name, 13.0 * s, 400, room);
        match note(d, low) {
            Some(n) => {
                let n = fonts.fit(&n, 11.0 * s, 400, room);
                let top = y + (row - (name.h + n.h) as f32) / 2.0;
                c.mask(&name, x, top, th.ink, alpha);
                c.mask(&n, x, top + name.h as f32, th.muted, 1.0);
            }
            None => c.mask(&name, x, y + centred(&letter, row as usize), th.ink, alpha),
        }
    }
    c
}

// ---------- pictures for checking and for the README ----------

/// Places canvases on a plain colour and saves the result.
#[cfg(feature = "shots")]
pub fn save_on(parts: &[(&Canvas, usize, usize)], w: usize, h: usize, back: [u32; 2], path: &std::path::Path) -> std::io::Result<()> {
    let mut out = Canvas::new(w, h);
    let (a, b) = (hex(back[0]), hex(back[1]));
    for y in 0..h {
        for x in 0..w {
            let t = x as f32 / w as f32;
            out.blend(x as isize, y as isize, [0, 1, 2].map(|i| a[i] + (b[i] - a[i]) * t), 1.0);
        }
    }
    for (c, ox, oy) in parts {
        for y in 0..c.h.min(h.saturating_sub(*oy)) {
            for x in 0..c.w.min(w.saturating_sub(*ox)) {
                let s = c.px[y * c.w + x];
                let d = &mut out.px[(y + oy) * w + x + ox];
                for i in 0..3 {
                    d[i] = s[i] + ((d[i] as u32 * (255 - s[3] as u32) + 127) / 255) as u8;
                }
            }
        }
    }
    let mut enc = png::Encoder::new(std::io::BufWriter::new(std::fs::File::create(path)?), w as u32, h as u32);
    enc.set_color(png::ColorType::Rgb);
    enc.set_depth(png::BitDepth::Eight);
    let data: Vec<u8> = out.px.iter().flat_map(|p| [p[2], p[1], p[0]]).collect();
    enc.write_header().and_then(|mut w| w.write_image_data(&data)).map_err(std::io::Error::other)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn icons_keep_their_area() {
        for i in Icon::ALL {
            let set = |px| icon(i, px).cov.iter().map(|c| *c as f32).sum::<f32>() / (px * px * 255.0);
            for px in [13.0, 20.0, 26.0, 37.0, 400.0] {
                assert!(set(320.0) > 0.1 && (set(px) - set(320.0)).abs() < 0.002, "{i:?} at {px}");
            }
        }
    }

    #[test]
    fn plain_text_looks_like_shaped_text() {
        let mut f = Fonts::new();
        for s in ["0%", "47%", "100%", "Empty", "Low", "Mid", "Full"] {
            for (px, weight) in [(12.0, 400), (18.0, 600), (32.0, 600)] {
                let (a, b) = (f.plain(s, px, weight), f.text(s, px, weight));
                assert!((a.w, a.h) == (b.w, b.h) && a.cov == b.cov, "{s} at {px}");
            }
        }
    }

    #[test]
    fn strip_catches_the_mouse_everywhere_and_fits() {
        let d = Device { id: String::new(), name: String::new(), kind: crate::devices::Kind::Mouse, charge: crate::devices::Charge::Percent(20), charging: false, asleep: None };
        for height in [8, 24, 48] {
            let set = Settings { size: 120, low: 20, colour: Some(0), ..Default::default() };
            let c = strip(&[Item { device: &d, shown: 1.0 }], &Look { settings: &set, scale: 1.5, height, light: false, hover: true });
            assert!(c.h == height && c.px.iter().all(|p| p[3] > 0 && p[..3].iter().all(|v| *v <= p[3])));
        }
        assert!(is_low(&d, &Settings { low: 20, ..Default::default() }) && !is_low(&d, &Settings::default()));
    }

    #[test]
    fn any_devices_on_any_taskbar() {
        let mut d = crate::Dice(2);
        for n in 0..600 {
            let devices: Vec<Device> = (0..d.below(if n % 20 == 0 { 41 } else { 4 })).map(|i| d.device(i)).collect();
            let set = d.settings();
            let (height, scale) = (n % 200 + 1, 1.0 + d.below(13) as f32 / 4.0);
            let items: Vec<Item> = devices.iter().map(|device| Item { device, shown: [0.0, 0.001, 0.5, 1.0][d.below(4)] }).collect();
            let c = strip(&items, &Look { settings: &set, scale, height, light: d.yes(), hover: d.yes() });
            assert!(c.h == height && c.px.iter().all(|p| p[3] > 0 && p[..3].iter().all(|v| *v <= p[3])), "{n}");
            if n % 20 == 1 {
                card(&devices.iter().collect::<Vec<_>>(), &set, scale, d.yes());
            }
        }
    }

    #[test]
    fn empty_and_endless_names() {
        let mut f = Fonts::new();
        assert!(f.text("", 14.0, 400).cov.iter().all(|c| *c == 0));
        let start = std::time::Instant::now();
        for s in ["W".repeat(1_000_000), "\u{1F469}\u{200D}\u{1F680}".repeat(100), "a".repeat(300)] {
            let m = f.fit(&s, 14.0, 400, 200);
            assert!(m.w <= 200 && m.w > 150);
        }
        assert!(start.elapsed() < Duration::from_secs(5));
    }
}
