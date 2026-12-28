//! Draws the batteries: a small float canvas, icons through resvg, text through GDI.
//! Each icon is its own gauge: solid from the bottom up to the battery level, outlined above it.

use crate::devices::{Device, Kind};
use std::time::Duration;
use windows_sys::Win32::Foundation::RECT;
use windows_sys::Win32::Graphics::Gdi::*;

pub struct Canvas {
    pub w: usize,
    pub h: usize,
    /// Premultiplied RGBA.
    pub px: Vec<[f32; 4]>,
}

fn q(v: f32) -> u8 {
    (v.clamp(0.0, 1.0) * 255.0 + 0.5) as u8
}

impl Canvas {
    pub fn new(w: usize, h: usize) -> Canvas {
        Canvas { w, h, px: vec![[0.0; 4]; w * h] }
    }

    fn blend(&mut self, x: isize, y: isize, rgb: Rgb, a: f32) {
        if a <= 0.0 || x < 0 || y < 0 || x as usize >= self.w || y as usize >= self.h {
            return;
        }
        let a = a.min(1.0);
        let d = &mut self.px[y as usize * self.w + x as usize];
        for i in 0..3 {
            d[i] = rgb[i] * a + d[i] * (1.0 - a);
        }
        d[3] = a + d[3] * (1.0 - a);
    }

    fn mask(&mut self, m: &Mask, x: f32, y: f32, rgb: Rgb, alpha: f32) {
        let (ox, oy) = (x.round() as isize, y.round() as isize);
        for ty in 0..m.h {
            for tx in 0..m.w {
                self.blend(ox + tx as isize, oy + ty as isize, rgb, m.cov[ty * m.w + tx] * alpha);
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
    fn round_rect(&mut self, r: [f32; 4], radius: f32, border: f32, rgb: Rgb, alpha: f32) {
        let (x0, y0, x1, y1) = (r[0], r[1], r[0] + r[2], r[1] + r[3]);
        for y in (y0 - 1.0) as isize..=(y1 + 1.0) as isize {
            for x in (x0 - 1.0) as isize..=(x1 + 1.0) as isize {
                let d = distance(x as f32 + 0.5, y as f32 + 0.5, r, radius);
                let mut cov = (0.5 - d).clamp(0.0, 1.0);
                if border > 0.0 {
                    cov *= (d + border + 0.5).clamp(0.0, 1.0);
                }
                self.blend(x, y, rgb, cov * alpha);
            }
        }
    }

    pub fn to_bgra_premul(&self) -> Vec<u8> {
        self.px.iter().flat_map(|p| [q(p[2]), q(p[1]), q(p[0]), q(p[3])]).collect()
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

type Rgb = [f32; 3];

const fn hex(v: u32) -> Rgb {
    [((v >> 16) & 255) as f32 / 255.0, ((v >> 8) & 255) as f32 / 255.0, (v & 255) as f32 / 255.0]
}

struct Theme {
    ink: Rgb,
    bolt: Rgb,
    card: Rgb,
    muted: Rgb,
    line: Rgb,
}
const DARK: Theme = Theme { ink: hex(0xFFFFFF), bolt: hex(0x7CC0FF), card: hex(0x1C1C1E), muted: hex(0xA6A6AB), line: hex(0x3A3A3D) };
const LIGHT: Theme = Theme { ink: hex(0x1A1A1A), bolt: hex(0x0067C0), card: hex(0xFBFBFB), muted: hex(0x5F5F64), line: hex(0xD9D9DC) };
/// Low battery. White on this reads on any taskbar colour, which red text alone does not.
const LOW: Rgb = hex(0xD92D27);
const WHITE: Rgb = hex(0xFFFFFF);

/// A reading older than this is drawn faded.
const OLD: Duration = Duration::from_secs(30 * 60);

// ---------- masks: text and icons ----------

struct Mask {
    w: usize,
    h: usize,
    cov: Vec<f32>,
}

impl Mask {
    /// First and last row with something in it.
    fn rows(&self) -> (usize, usize) {
        let ink = |y: &usize| self.cov[y * self.w..(y + 1) * self.w].iter().any(|c| *c > 0.25);
        ((0..self.h).find(ink).unwrap_or(0), (0..self.h).rev().find(ink).unwrap_or(self.h.saturating_sub(1)))
    }
}

impl Mask {
    /// Cuts the empty columns off both sides, so narrow shapes keep the same distance to their number.
    fn trim(self) -> Mask {
        let ink = |x: &usize| (0..self.h).any(|y| self.cov[y * self.w + x] > 0.02);
        let (Some(a), Some(b)) = ((0..self.w).find(ink), (0..self.w).rev().find(ink)) else { return self };
        let cov = (0..self.h).flat_map(|y| self.cov[y * self.w + a..=y * self.w + b].to_vec()).collect();
        Mask { w: b + 1 - a, h: self.h, cov }
    }
}

/// One line of text as a coverage mask, with greyscale smoothing.
fn text(s: &str, px: f32, weight: i32) -> Mask {
    // Windows 11 draws its clock in this face; Windows 10 falls back to Segoe UI.
    const FACES: [&str; 2] = ["Segoe UI Variable Text", "Segoe UI"];
    unsafe {
        let dc = CreateCompatibleDC(std::ptr::null_mut());
        let mut font: HFONT = std::ptr::null_mut();
        for face in FACES {
            let name: Vec<u16> = face.encode_utf16().chain(std::iter::once(0)).collect();
            font = CreateFontW(
                -(px.round() as i32), 0, 0, 0, weight, 0, 0, 0, DEFAULT_CHARSET as u32, OUT_TT_PRECIS as u32,
                CLIP_DEFAULT_PRECIS as u32, ANTIALIASED_QUALITY as u32, (DEFAULT_PITCH | FF_SWISS) as u32, name.as_ptr(),
            );
            let old = SelectObject(dc, font as HGDIOBJ);
            let mut got = [0u16; 64];
            let n = GetTextFaceW(dc, 64, got.as_mut_ptr()).max(1) as usize;
            SelectObject(dc, old);
            if face == FACES[1] || String::from_utf16_lossy(&got[..n]).trim_end_matches('\0').starts_with(face) {
                break;
            }
            DeleteObject(font as HGDIOBJ);
        }
        let old_font = SelectObject(dc, font as HGDIOBJ);
        let s: Vec<u16> = s.encode_utf16().collect();
        let mut rc = RECT { left: 0, top: 0, right: 0, bottom: 0 };
        DrawTextW(dc, s.as_ptr(), s.len() as i32, &mut rc, DT_CALCRECT | DT_SINGLELINE | DT_NOPREFIX);
        let (w, h) = ((rc.right.max(1) + 2) as usize, rc.bottom.max(1) as usize);
        let (bmp, bits) = bitmap(dc, w, h);
        let mut cov = vec![0.0; w * h];
        if !bits.is_null() {
            let old = SelectObject(dc, bmp as HGDIOBJ);
            std::ptr::write_bytes(bits, 0, w * h * 4);
            SetBkMode(dc, TRANSPARENT as i32);
            SetTextColor(dc, 0x00FF_FFFF);
            let mut rc = RECT { left: 1, top: 0, right: w as i32, bottom: h as i32 };
            DrawTextW(dc, s.as_ptr(), s.len() as i32, &mut rc, DT_SINGLELINE | DT_NOPREFIX);
            GdiFlush();
            let data = std::slice::from_raw_parts(bits, w * h * 4);
            cov = data.chunks_exact(4).map(|p| p[1] as f32 / 255.0).collect();
            SelectObject(dc, old);
            DeleteObject(bmp as HGDIOBJ);
        }
        SelectObject(dc, old_font);
        DeleteObject(font as HGDIOBJ);
        DeleteDC(dc);
        Mask { w, h, cov }
    }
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

/// Shortens text to fit, with "…".
fn fit(s: &str, px: f32, weight: i32, max: usize) -> Mask {
    let m = text(s, px, weight);
    if m.w <= max {
        return m;
    }
    let mut cut: Vec<char> = s.chars().collect();
    while cut.len() > 1 {
        cut.pop();
        let m = text(&format!("{}…", cut.iter().collect::<String>().trim_end()), px, weight);
        if m.w <= max {
            return m;
        }
    }
    text("…", px, weight)
}

const BOLT: &str = include_str!("../assets/icons/bolt.svg");

/// The outline and the solid version of an icon.
type Art = (&'static str, &'static str);

macro_rules! art {
    ($name:literal) => {
        (include_str!(concat!("../assets/icons/", $name, ".svg")), include_str!(concat!("../assets/icons/", $name, "-fill.svg")))
    };
}
const NO_DEVICE: Art = art!("battery");

fn art(d: &Device) -> Art {
    match d.kind {
        Kind::Mouse => art!("mouse"),
        Kind::Keyboard => art!("keyboard"),
        // Gaming headsets come with their own receiver and a microphone arm; Bluetooth ones rarely do.
        Kind::Headset if d.id.starts_with("bluetooth:") => art!("headphones"),
        Kind::Headset => art!("headset_mic"),
        Kind::Controller if d.id.starts_with("sony:") => art!("stadia_controller"),
        Kind::Controller => art!("sports_esports"),
        Kind::Phone => art!("phone"),
        Kind::Pen => art!("stylus"),
        Kind::Other => NO_DEVICE,
    }
}

fn icon(svg: &str, size: f32) -> Mask {
    let n = size.round().max(1.0) as usize;
    let mut cov = vec![0.0; n * n];
    if let (Ok(tree), Some(mut pm)) = (
        resvg::usvg::Tree::from_str(svg, &resvg::usvg::Options::default()),
        resvg::tiny_skia::Pixmap::new(n as u32, n as u32),
    ) {
        let k = n as f32 / tree.size().width();
        resvg::render(&tree, resvg::tiny_skia::Transform::from_scale(k, k), &mut pm.as_mut());
        cov = pm.data().chunks_exact(4).map(|p| p[3] as f32 / 255.0).collect();
    }
    Mask { w: n, h: n, cov }
}

/// The icon as a gauge: solid up to `level`, outlined above it.
fn gauge(art: Art, size: f32, level: f32) -> Mask {
    let (mut m, solid) = (icon(art.0, size), icon(art.1, size));
    let (top, bottom) = m.rows();
    let line = bottom as f32 + 1.0 - (bottom + 1 - top) as f32 * level.clamp(0.0, 1.0);
    for (i, c) in m.cov.iter_mut().enumerate() {
        let full = ((i / m.w) as f32 + 1.0 - line).clamp(0.0, 1.0);
        *c += (solid.cov[i] - *c) * full;
    }
    m.trim()
}

// ---------- the taskbar strip ----------

/// How much of an entry is shown while it slides in or out, 0 to 1.
pub struct Item<'a> {
    pub device: &'a Device,
    pub shown: f32,
}

pub struct Look {
    pub scale: f32,
    /// Height of the taskbar in pixels.
    pub height: usize,
    pub light: bool,
    pub hover: bool,
}

fn faded(d: &Device) -> bool {
    d.asleep.is_some_and(|t| t.elapsed() > OLD)
}

/// Middle of a mask's ink, so digits and icons line up by eye and not by font metrics.
fn centred(m: &Mask, h: usize) -> f32 {
    let (a, b) = m.rows();
    (h as f32 - (b + 1 - a) as f32) / 2.0 - a as f32
}

pub fn strip(items: &[Item], look: &Look) -> Canvas {
    let s = look.scale;
    let th = if look.light { &LIGHT } else { &DARK };
    let (pad, gap) = (7.0 * s, 5.0 * s);
    struct Part {
        icon: Mask,
        bolt: Option<Mask>,
        text: Option<Mask>,
        width: f32,
        low: bool,
        alpha: f32,
    }
    // Digits line up on the height of "0", so numbers never jump up or down as they change.
    let reference = text("0", 12.0 * s, 400);
    let baseline = centred(&reference, look.height);
    let mut parts: Vec<Part> = items
        .iter()
        .map(|i| {
            let d = i.device;
            let low = d.charge.is_low() && !d.charging;
            let icon = gauge(art(d), 18.0 * s, d.charge.fraction());
            let bolt = d.charging.then(|| self::icon(BOLT, 13.0 * s).trim());
            let text = text(&d.charge.text(), 12.0 * s, if low { 600 } else { 400 });
            let width = pad + icon.w as f32 + gap + bolt.as_ref().map_or(0.0, |b| b.w as f32 + 2.0 * s) + text.w as f32 + pad;
            let shown = i.shown * i.shown * (3.0 - 2.0 * i.shown);
            Part { icon, bolt, text: Some(text), width: width * shown, low, alpha: shown * if faded(d) { 0.65 } else { 1.0 } }
        })
        .collect();
    if parts.is_empty() {
        let icon = gauge(NO_DEVICE, 16.0 * s, 0.0);
        let width = 2.0 * pad + icon.w as f32;
        parts.push(Part { icon, bolt: None, text: None, width, low: false, alpha: 1.0 });
    }
    let total: f32 = parts.iter().map(|p| p.width).sum();
    let mut c = Canvas::new(total.ceil().max(1.0) as usize, look.height);
    // Almost invisible, but enough for Windows to give us the mouse between the icons too.
    for p in &mut c.px {
        p[3] = 1.0 / 255.0;
    }
    let box_h = (26.0 * s).min(look.height as f32 - 4.0);
    let box_y = ((look.height as f32 - box_h) / 2.0).round();
    if look.hover {
        c.round_rect([0.0, box_y, c.w as f32, box_h], 5.0 * s, 0.0, th.ink, 0.10);
    }
    let mut x = 0.0;
    for p in &parts {
        let (ink, bolt_ink) = if p.low { (WHITE, WHITE) } else { (th.ink, th.bolt) };
        if p.low {
            let h = 20.0 * s;
            c.round_rect([x + 2.0 * s, ((look.height as f32 - h) / 2.0).round(), (p.width - 4.0 * s).max(0.0), h], h / 2.0, 0.0, LOW, p.alpha);
        }
        let mut at = x + pad;
        let middle = |m: &Mask| (look.height as f32 - m.h as f32) / 2.0;
        let mut put = |m: &Mask, x: f32, y: f32, ink: Rgb| {
            if !look.light && !p.low {
                c.shade(m, x, y, p.alpha);
            }
            c.mask(m, x, y, ink, p.alpha);
        };
        put(&p.icon, at, middle(&p.icon), ink);
        at += p.icon.w as f32 + gap;
        if let Some(b) = &p.bolt {
            put(b, at, middle(b), bolt_ink);
            at += b.w as f32 + 2.0 * s;
        }
        if let Some(t) = &p.text {
            put(t, at, baseline, ink);
        }
        x += p.width;
    }
    c
}

// ---------- the card on hover ----------

fn note(d: &Device) -> Option<String> {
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
    d.charge.is_low().then(|| "Charge it soon".into())
}

/// Margin around the card for its shadow, in unscaled pixels.
pub const CARD_MARGIN: f32 = 16.0;

pub fn card(devices: &[&Device], s: f32, light: bool) -> Canvas {
    let th = if light { &LIGHT } else { &DARK };
    let (m, pad, row, icon_w) = (CARD_MARGIN * s, 14.0 * s, 44.0 * s, 22.0 * s);
    // As wide as the longest name needs, within reason. 128 is the rest of a row.
    let longest = devices.iter().map(|d| text(&d.name, 13.0 * s, 400).w).max().unwrap_or(0) as f32;
    let w = (longest + 128.0 * s).clamp(264.0 * s, 380.0 * s).ceil();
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
        let a = text("No wireless devices yet", 13.0 * s, 400);
        let b = text("Turn one on, or move your mouse to wake it", 11.0 * s, 400);
        c.mask(&a, m + pad, m + h / 2.0 - a.h as f32, th.ink, 1.0);
        c.mask(&b, m + pad, m + h / 2.0, th.muted, 1.0);
        return c;
    }
    let (number, letter) = (text("0", 16.0 * s, 600), text("H", 13.0 * s, 400));
    for (i, d) in devices.iter().enumerate() {
        let y = m + 6.0 * s + row * i as f32;
        let low = d.charge.is_low() && !d.charging;
        let alpha = if faded(d) { 0.65 } else { 1.0 };
        let g = gauge(art(d), icon_w, d.charge.fraction());
        c.mask(&g, m + pad + (icon_w - g.w as f32) / 2.0, y + (row - g.h as f32) / 2.0, th.ink, alpha);
        let level = text(&d.charge.text(), 16.0 * s, 600);
        let lx = m + w - pad - level.w as f32;
        if low {
            let h = 24.0 * s;
            c.round_rect([lx - 7.0 * s, y + (row - h) / 2.0, level.w as f32 + 14.0 * s, h], h / 2.0, 0.0, LOW, alpha);
        }
        c.mask(&level, lx, y + centred(&number, row as usize), if low { WHITE } else { th.ink }, alpha);
        let mut right = lx;
        if d.charging {
            let b = icon(BOLT, 17.0 * s).trim();
            right -= b.w as f32 + 5.0 * s;
            c.mask(&b, right, y + (row - b.h as f32) / 2.0, th.bolt, 1.0);
        }
        let x = m + pad + icon_w + 12.0 * s;
        let room = (right - x - 12.0 * s).max(20.0) as usize;
        let name = fit(&d.name, 13.0 * s, 400, room);
        match note(d) {
            Some(n) => {
                let n = fit(&n, 11.0 * s, 400, room);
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
pub fn save_on(parts: &[(&Canvas, usize, usize)], w: usize, h: usize, back: [u32; 2], path: &std::path::Path) -> std::io::Result<()> {
    let mut out = Canvas::new(w, h);
    let (a, b) = (hex(back[0]), hex(back[1]));
    for y in 0..h {
        for x in 0..w {
            let t = x as f32 / w as f32;
            out.px[y * w + x] = [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t, a[2] + (b[2] - a[2]) * t, 1.0];
        }
    }
    for (c, ox, oy) in parts {
        for y in 0..c.h.min(h.saturating_sub(*oy)) {
            for x in 0..c.w.min(w.saturating_sub(*ox)) {
                let s = c.px[y * c.w + x];
                let d = &mut out.px[(y + oy) * w + x + ox];
                for i in 0..3 {
                    d[i] = s[i] + d[i] * (1.0 - s[3]);
                }
            }
        }
    }
    let mut enc = png::Encoder::new(std::io::BufWriter::new(std::fs::File::create(path)?), w as u32, h as u32);
    enc.set_color(png::ColorType::Rgb);
    enc.set_depth(png::BitDepth::Eight);
    let data: Vec<u8> = out.px.iter().flat_map(|p| [q(p[0]), q(p[1]), q(p[2])]).collect();
    enc.write_header().and_then(|mut w| w.write_image_data(&data)).map_err(std::io::Error::other)
}
