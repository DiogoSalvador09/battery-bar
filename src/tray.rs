//! One icon per device in the notification area, each just its number.
//! Drawn with GDI only when something changes.

use std::time::{Duration, Instant};
use windows_sys::core::BOOL;
use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::Graphics::Gdi::*;
use windows_sys::Win32::System::LibraryLoader::*;
use windows_sys::Win32::UI::HiDpi::*;
use windows_sys::Win32::UI::Shell::*;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

/// Icon number of the one that only carries a notification. Devices start above it.
const NOTICE: u32 = 1;
/// Removing an icon can take its notification off the screen, so wait well past the usual 5 seconds.
const NOTICE_TIME: Duration = Duration::from_secs(15);
const EMPTY_TIP: &str = "No wireless devices yet";
const DASH: &str = "-";

const WHITE: u32 = 0xFFFFFF;
const BLACK: u32 = 0x1A1A1A;
const RED: u32 = 0xD92D27;
const BLUE_ON_DARK: u32 = 0x7CC0FF;
const BLUE_ON_LIGHT: u32 = 0x0067C0;

pub struct TrayItem<'a> {
    pub id: &'a str,
    pub tip: String,
    /// "54", "100", "Low" and so on, or "" when unknown.
    pub text: String,
    pub low: bool,
    pub charging: bool,
}

/// Everything that decides how an icon looks.
#[derive(Clone, PartialEq)]
struct Face {
    text: String,
    low: bool,
    charging: bool,
    light: bool,
    size: i32,
}

struct Icon {
    uid: u32,
    id: String,
    tip: String,
    face: Face,
    image: HICON,
    /// Explorer has it. False when it was not ready yet, so the next update tries again.
    added: bool,
}

impl Drop for Icon {
    fn drop(&mut self) {
        unsafe { DestroyIcon(self.image) };
    }
}

type Notify = unsafe extern "system" fn(NOTIFY_ICON_MESSAGE, *const NOTIFYICONDATAW) -> BOOL;

/// Drop it before its window is destroyed, or Explorer keeps the icons until the mouse passes.
pub struct Tray {
    hwnd: HWND,
    message: u32,
    shell: Option<Notify>,
    icons: Vec<Icon>,
    /// The temporary icon and when it last showed something.
    notice: Option<(Icon, Instant)>,
}

impl Tray {
    /// Shows nothing until `update` or `notify`.
    pub fn new(hwnd: HWND, callback_message: u32) -> Tray {
        // Looked up here and not imported, so shell32 stays out of memory without tray icons.
        let shell = import("shell32.dll", c"Shell_NotifyIconW").map(|f| unsafe { std::mem::transmute::<_, Notify>(f) });
        Tray { hwnd, message: callback_message, shell, icons: Vec::new(), notice: None }
    }

    /// Makes the icons match `items`. Costs nothing when nothing changed.
    pub fn update(&mut self, items: &[TrayItem], light: bool, dpi: u32) {
        self.tidy();
        let none = [TrayItem { id: "", tip: EMPTY_TIP.into(), text: DASH.into(), low: false, charging: false }];
        let items = if items.is_empty() { &none } else { items };
        let size = unsafe { GetSystemMetricsForDpi(SM_CXSMICON, dpi) }.max(16);
        let (keep, gone) = std::mem::take(&mut self.icons).into_iter().partition(|i: &Icon| items.iter().any(|n| n.id == i.id));
        self.icons = keep;
        gone.iter().for_each(|i| self.remove(i));
        for item in items {
            let face = Face { text: short(&item.text), low: item.low && !item.charging, charging: item.charging, light, size };
            let at = self.icons.iter().position(|i| i.id == item.id);
            let Some(at) = at else {
                let uid = pick_uid(item.id, |u| self.icons.iter().any(|i| i.uid == u));
                let mut icon = Icon { uid, id: item.id.into(), tip: item.tip.clone(), image: draw(&face), face, added: false };
                self.add(&mut icon);
                self.icons.push(icon);
                continue;
            };
            let mut icon = self.icons.swap_remove(at);
            let mut data = self.data(icon.uid);
            if icon.face != face {
                unsafe { DestroyIcon(icon.image) };
                icon.image = draw(&face);
                icon.face = face;
                data.uFlags |= NIF_ICON;
                data.hIcon = icon.image;
            }
            if icon.tip != item.tip {
                icon.tip = item.tip.clone();
                data.uFlags |= NIF_TIP;
                copy(&mut data.szTip, &icon.tip);
            }
            if !icon.added || (data.uFlags != NIF_SHOWTIP && !self.send(NIM_MODIFY, &data)) {
                self.add(&mut icon);
            }
            self.icons.push(icon);
        }
    }

    /// Explorer restarted and forgot every icon. It also says so when only the scaling changed.
    pub fn restore(&mut self) {
        if let Some((icon, _)) = self.notice.take() {
            self.remove(&icon);
        }
        let mut icons = std::mem::take(&mut self.icons);
        icons.iter_mut().for_each(|i| self.add(i));
        self.icons = icons;
    }

    /// Shows a Windows notification, from a device icon or else from a temporary one.
    pub fn notify(&mut self, title: &str, text: &str) {
        let uid = match self.icons.iter().find(|i| i.added) {
            Some(i) => i.uid,
            None => {
                if let Some((_, shown)) = &mut self.notice {
                    *shown = Instant::now();
                } else {
                    let size = unsafe { GetSystemMetricsForDpi(SM_CXSMICON, GetDpiForWindow(self.hwnd).max(96)) }.max(16);
                    let face = Face { text: "!".into(), low: true, charging: false, light: false, size };
                    let mut icon = Icon { uid: NOTICE, id: String::new(), tip: title.into(), image: draw(&face), face, added: false };
                    self.add(&mut icon);
                    self.notice = Some((icon, Instant::now()));
                }
                NOTICE
            }
        };
        let mut data = self.data(uid);
        data.uFlags |= NIF_INFO;
        data.dwInfoFlags = NIIF_RESPECT_QUIET_TIME;
        copy(&mut data.szInfoTitle, title);
        copy(&mut data.szInfo, text);
        self.send(NIM_MODIFY, &data);
    }

    /// Takes the temporary icon away once its notification had time to be read. Call it now and then:
    /// Windows can report the end of a notification within 3 seconds, too early to rely on.
    pub fn tidy(&mut self) {
        if let Some((icon, _)) = self.notice.take_if(|(_, shown)| shown.elapsed() > NOTICE_TIME) {
            self.remove(&icon);
        }
    }

    fn data(&self, uid: u32) -> NOTIFYICONDATAW {
        NOTIFYICONDATAW {
            cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: self.hwnd,
            uID: uid,
            uFlags: NIF_SHOWTIP,
            ..Default::default()
        }
    }

    fn send(&self, what: NOTIFY_ICON_MESSAGE, data: &NOTIFYICONDATAW) -> bool {
        self.shell.is_some_and(|f| unsafe { f(what, data) != 0 })
    }

    fn add(&self, icon: &mut Icon) {
        let mut data = self.data(icon.uid);
        data.uFlags |= NIF_MESSAGE | NIF_ICON | NIF_TIP;
        data.uCallbackMessage = self.message;
        data.hIcon = icon.image;
        copy(&mut data.szTip, &icon.tip);
        // A busy Explorer can add it and still answer too late, hence the second try.
        icon.added = self.send(NIM_ADD, &data) || self.send(NIM_MODIFY, &data);
        data.Anonymous.uVersion = NOTIFYICON_VERSION_4;
        self.send(NIM_SETVERSION, &data);
    }

    fn remove(&self, icon: &Icon) {
        self.send(NIM_DELETE, &self.data(icon.uid));
    }
}

impl Drop for Tray {
    fn drop(&mut self) {
        self.icons.iter().chain(self.notice.as_ref().map(|n| &n.0)).for_each(|i| self.remove(i));
    }
}

/// A function from a system library that is loaded only when needed.
pub fn import(dll: &str, name: &std::ffi::CStr) -> FARPROC {
    unsafe {
        let lib = LoadLibraryExW(crate::install::wide(dll).as_ptr(), std::ptr::null_mut(), LOAD_LIBRARY_SEARCH_SYSTEM32);
        if lib.is_null() { None } else { GetProcAddress(lib, name.as_ptr() as *const u8) }
    }
}

/// Numbers stay, words become their first letter: a whole word is unreadable at 16 pixels.
fn short(text: &str) -> String {
    if text.starts_with(|c: char| c.is_ascii_digit()) {
        return text.chars().take_while(char::is_ascii_digit).collect();
    }
    text.chars().take(1).flat_map(char::to_uppercase).collect()
}

/// The same number for the same device every time, so Windows remembers where the user put its icon.
/// Clicks report only 16 bits of it.
fn pick_uid(id: &str, taken: impl Fn(u32) -> bool) -> u32 {
    let hash = id.bytes().fold(0x811C_9DC5u32, |h, b| (h ^ b as u32).wrapping_mul(0x0100_0193));
    let mut uid = (hash ^ (hash >> 16)) & 0xFFFF;
    while uid <= NOTICE || taken(uid) {
        uid = (uid + 1) & 0xFFFF;
    }
    uid
}

/// Copies text into a fixed field: always ends in zero and never splits a character in two.
fn copy(to: &mut [u16], text: &str) {
    let mut at = 0;
    for c in text.chars() {
        if at + c.len_utf16() >= to.len() {
            break;
        }
        at += c.encode_utf16(&mut to[at..]).len();
    }
    to[at..].fill(0);
}

// ---------- drawing ----------

/// Straight (not premultiplied) BGRA with a coverage per pixel, which is what icons want.
struct Pixels {
    n: i32,
    px: Vec<[f32; 4]>,
}

impl Pixels {
    fn blend(&mut self, x: i32, y: i32, rgb: u32, a: f32) {
        if a <= 0.0 || x < 0 || y < 0 || x >= self.n || y >= self.n {
            return;
        }
        let d = &mut self.px[(y * self.n + x) as usize];
        let all = a + d[3] * (1.0 - a);
        for i in 0..3 {
            let c = (rgb >> (8 * i) & 255) as f32;
            d[i] = (c * a + d[i] * d[3] * (1.0 - a)) / all;
        }
        d[3] = all;
    }

    /// Fills a shape with smooth edges.
    fn fill(&mut self, rgb: u32, inside: impl Fn(f32, f32) -> bool) {
        for y in 0..self.n {
            for x in 0..self.n {
                let hits = (0..64).filter(|i| inside(x as f32 + ((i % 8) as f32 + 0.5) / 8.0, y as f32 + ((i / 8) as f32 + 0.5) / 8.0)).count();
                self.blend(x, y, rgb, hits as f32 / 64.0);
            }
        }
    }

    fn round_rect(&mut self, rgb: u32, [x0, y0, x1, y1]: [f32; 4], r: f32) {
        self.fill(rgb, |x, y| {
            let (dx, dy) = ((x0 + r - x).max(x - x1 + r).max(0.0), (y0 + r - y).max(y - y1 + r).max(0.0));
            dx * dx + dy * dy <= r * r
        });
    }

    /// A lightning bolt over the whole icon.
    fn bolt(&mut self, rgb: u32) {
        const SHAPE: [(f32, f32); 6] = [(9.5, 1.0), (3.0, 9.0), (7.5, 9.0), (6.5, 15.0), (13.0, 7.0), (8.5, 7.0)];
        let s = self.n as f32 / 16.0;
        self.fill(rgb, |x, y| {
            let (x, y) = (x / s, y / s);
            (0..6).fold(false, |inside, i| {
                let ((ax, ay), (bx, by)) = (SHAPE[i], SHAPE[(i + 1) % 6]);
                inside ^ ((ay > y) != (by > y) && x < ax + (y - ay) * (bx - ax) / (by - ay))
            })
        });
    }

    fn bytes(&self) -> Vec<u8> {
        self.px.iter().flat_map(|p| [p[0] + 0.5, p[1] + 0.5, p[2] + 0.5, p[3] * 255.0 + 0.5].map(|v| v as u8)).collect()
    }
}

fn paint(face: &Face) -> Pixels {
    let n = face.size;
    let s = n as f32 / 16.0;
    let mut p = Pixels { n, px: vec![[0.0; 4]; (n * n) as usize] };
    let ink = if face.low || !face.light { WHITE } else { BLACK };
    let blue = if face.light { BLUE_ON_LIGHT } else { BLUE_ON_DARK };
    match face.text.as_str() {
        DASH => {
            // On whole pixels, or it turns into a grey smear.
            let (t, h) = ((7.0 * s).round(), (2.0 * s).round());
            p.round_rect(ink, [3.0 * s, t, 13.0 * s, t + h].map(f32::round), h / 2.0);
        }
        "" => p.bolt(if face.charging { blue } else { ink }),
        text => {
            let (mut w, mut h, mut room) = (n, (11.0 * s).round() as i32, n);
            if face.low {
                p.round_rect(RED, [0.0, 0.0, n as f32, n as f32], 4.0 * s);
                (w, h) = (n - (2.0 * s).round() as i32, (10.0 * s).round() as i32);
            } else if face.charging {
                let line = (2.0 * s).round();
                p.round_rect(blue, [(2.0 * s).round(), n as f32 - line, n as f32 - (2.0 * s).round(), n as f32], line / 2.0);
                room = n - line as i32 - 1;
            }
            // Three digits only stay tall in a narrow face.
            let font = if text.len() > 2 { "Bahnschrift Condensed" } else { "Segoe UI Semibold" };
            let (w, h, ink_at) = lettering(text, font, w, h);
            let (x, y) = ((n - w) / 2, (room - h + 1) / 2);
            for (i, a) in ink_at.iter().enumerate() {
                p.blend(x + i as i32 % w, y + i as i32 / w, ink, *a as f32 / 255.0);
            }
        }
    }
    p
}

fn draw(face: &Face) -> HICON {
    let p = paint(face);
    unsafe {
        let color = CreateBitmap(p.n, p.n, 1, 32, p.bytes().as_ptr() as *const _);
        // Rows of a mask are padded to 16 bits. All zero: the alpha channel decides.
        let mask = CreateBitmap(p.n, p.n, 1, 1, vec![0u8; ((p.n + 15) / 16 * 2 * p.n) as usize].as_ptr() as *const _);
        let icon = CreateIconIndirect(&ICONINFO { fIcon: 1, xHotspot: 0, yHotspot: 0, hbmMask: mask, hbmColor: color });
        DeleteObject(color);
        DeleteObject(mask);
        icon
    }
}

/// Coverage of a line of text at the largest size that fits: width, height and values.
fn lettering(text: &str, face: &str, max_w: i32, max_h: i32) -> (i32, i32, Vec<u8>) {
    let s: Vec<u16> = text.encode_utf16().collect();
    let face = crate::install::wide(face);
    let (w, h) = (max_w * 3, max_h * 3);
    let mut found = (0, 0, Vec::new());
    unsafe {
        let mut bmi: BITMAPINFO = std::mem::zeroed();
        bmi.bmiHeader = header(w, h);
        let mut bits = std::ptr::null_mut();
        let dc = CreateCompatibleDC(std::ptr::null_mut());
        let bmp = CreateDIBSection(dc, &bmi, DIB_RGB_COLORS, &mut bits, std::ptr::null_mut(), 0);
        if !bits.is_null() {
            let old_bmp = SelectObject(dc, bmp);
            SetBkMode(dc, TRANSPARENT as i32);
            SetTextColor(dc, WHITE);
            for size in (max_h / 2..=max_h * 3 / 2 + 1).rev() {
                let font = CreateFontW(-size, 0, 0, 0, 400, 0, 0, 0, DEFAULT_CHARSET as u32, 0, 0, ANTIALIASED_QUALITY as u32, 0, face.as_ptr());
                let old = SelectObject(dc, font);
                std::ptr::write_bytes(bits as *mut u8, 0, (w * h * 4) as usize);
                // Without this flag Windows loads its text shaping libraries, for plain digits.
                ExtTextOutW(dc, 4, 0, ETO_IGNORELANGUAGE, std::ptr::null(), s.as_ptr(), s.len() as u32, std::ptr::null());
                GdiFlush();
                SelectObject(dc, old);
                DeleteObject(font);
                let px = std::slice::from_raw_parts(bits as *const u32, (w * h) as usize);
                let ink = |x: i32, y: i32| (px[(y * w + x) as usize] & 255) as u8;
                let cols: Vec<i32> = (0..w).filter(|x| (0..h).any(|y| ink(*x, y) > 40)).collect();
                let rows: Vec<i32> = (0..h).filter(|y| (0..w).any(|x| ink(x, *y) > 40)).collect();
                let (Some(l), Some(r), Some(t), Some(b)) = (cols.first(), cols.last(), rows.first(), rows.last()) else { continue };
                let (iw, ih) = (r - l + 1, b - t + 1);
                if iw <= max_w && ih <= max_h {
                    found = (iw, ih, (0..iw * ih).map(|i| ink(l + i % iw, t + i / iw)).collect());
                    break;
                }
            }
            SelectObject(dc, old_bmp);
        }
        DeleteObject(bmp);
        DeleteDC(dc);
    }
    found
}

/// A 32-bit bitmap with the first row on top.
fn header(w: i32, h: i32) -> BITMAPINFOHEADER {
    BITMAPINFOHEADER {
        biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
        biWidth: w,
        biHeight: -h,
        biPlanes: 1,
        biBitCount: 32,
        ..Default::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn face(text: &str, low: bool, charging: bool, light: bool, size: i32) -> Face {
        Face { text: short(text), low, charging, light, size }
    }

    /// Writes every state to shots/tray.bmp, drawn by Windows from the finished icons.
    #[test]
    fn sheet() {
        const STATES: [(&str, bool, bool); 20] = [
            ("5", false, false), ("11", false, false), ("54", false, false), ("88", false, false), ("100", false, false),
            ("Full", false, false), ("Mid", false, false), ("Low", false, false), ("Empty", false, false),
            ("5", true, false), ("14", true, false), ("Low", true, false), ("Empty", true, false), ("!", true, false),
            ("54", false, true), ("88", false, true), ("100", false, true), ("", false, false), ("", false, true), (DASH, false, false),
        ];
        let (w, h) = (STATES.len() as i32 * 36, 8 * 36);
        unsafe {
            let dc = CreateCompatibleDC(std::ptr::null_mut());
            let mut bmi: BITMAPINFO = std::mem::zeroed();
            bmi.bmiHeader = header(w, h);
            let mut bits = std::ptr::null_mut();
            let bmp = CreateDIBSection(dc, &bmi, DIB_RGB_COLORS, &mut bits, std::ptr::null_mut(), 0);
            let old = SelectObject(dc, bmp);
            let px = std::slice::from_raw_parts_mut(bits as *mut u8, (w * h * 4) as usize);
            for (i, b) in px.iter_mut().enumerate() {
                *b = if i as i32 / (w * 4) < h / 2 { 0x1C } else { 0xF0 };
            }
            for (row, n) in [16, 20, 24, 32, 16, 20, 24, 32].into_iter().enumerate() {
                for (col, (text, low, charging)) in STATES.into_iter().enumerate() {
                    let icon = draw(&face(text, low, charging, row > 3, n));
                    assert!(!icon.is_null());
                    let at = (36 - n) / 2;
                    assert!(DrawIconEx(dc, col as i32 * 36 + at, row as i32 * 36 + at, icon, n, n, 0, std::ptr::null_mut(), DI_NORMAL) != 0);
                    DestroyIcon(icon);
                }
            }
            GdiFlush();
            save("tray", w, h, px);
            SelectObject(dc, old);
            DeleteObject(bmp);
            DeleteDC(dc);
        }
    }

    #[test]
    fn words_become_letters() {
        let all = ["54", "54%", "100", "Low", "full", "Empty", "", "!", DASH].map(short);
        assert_eq!(all, ["54", "54", "100", "L", "F", "E", "", "!", "-"]);
    }

    #[test]
    fn long_tips_are_cut_between_characters() {
        let mut tip = [7u16; 128];
        copy(&mut tip, &"a".repeat(300));
        assert_eq!((tip[126], tip[127]), (97, 0));
        copy(&mut tip, &format!("{}🎧", "a".repeat(126)));
        assert_eq!((tip[125], tip[126], tip[127]), (97, 0, 0));
        copy(&mut tip, &format!("{}🎧", "a".repeat(125)));
        assert_eq!(String::from_utf16_lossy(&tip[125..127]), "🎧");
        copy(&mut tip, "");
        assert_eq!(tip, [0; 128]);
    }

    #[test]
    fn uids_are_stable_and_never_clash() {
        assert_eq!(pick_uid("xbox:0", |_| false), pick_uid("xbox:0", |_| false));
        let mut seen = Vec::new();
        for i in 0..2000 {
            let uid = pick_uid(&format!("device:{i}"), |u| seen.contains(&u));
            assert!(uid > NOTICE && uid <= 0xFFFF && !seen.contains(&uid));
            seen.push(uid);
        }
    }

    #[test]
    fn colours_and_edges() {
        let at = |p: &Pixels, x: i32, y: i32| p.px[(y * p.n + x) as usize];
        let low = paint(&face("5", true, false, true, 16));
        assert_eq!(at(&low, 1, 8), [0x27 as f32, 0x2D as f32, 0xD9 as f32, 1.0]);
        assert!(at(&low, 0, 0)[3] < 0.2, "rounded corner");
        for (light, ink) in [(false, 255.0), (true, 26.0)] {
            let p = paint(&face("100", false, false, light, 16));
            assert!(p.px.iter().any(|c| c[3] == 1.0));
            assert!(p.px.iter().filter(|c| c[3] > 0.0).all(|c| (c[0] - ink).abs() < 0.01));
        }
    }

    #[test]
    fn drawing_leaks_nothing() {
        use windows_sys::Win32::System::Threading::{GetCurrentProcess, GetGuiResources, GR_GDIOBJECTS, GR_USEROBJECTS};
        let count = || unsafe { GetGuiResources(GetCurrentProcess(), GR_GDIOBJECTS) + GetGuiResources(GetCurrentProcess(), GR_USEROBJECTS) };
        let round = || (0..100).for_each(|i| {
            unsafe { DestroyIcon(draw(&face(&i.to_string(), i < 15, i % 2 == 0, false, 16))) };
        });
        round();
        let before = count();
        (0..3).for_each(|_| round());
        // Other tests draw at the same time, so a few may be in use right now.
        assert!(count() < before + 50, "{before} then {}", count());
    }

    thread_local! {
        static SENT: std::cell::RefCell<Vec<(u32, u32, u32)>> = const { std::cell::RefCell::new(Vec::new()) };
    }

    /// Stands in for Explorer and notes what it was told.
    unsafe extern "system" fn explorer(what: u32, data: *const NOTIFYICONDATAW) -> BOOL {
        SENT.with(|s| s.borrow_mut().push((what, (*data).uID, (*data).uFlags & !NIF_SHOWTIP)));
        1
    }

    #[test]
    fn only_changes_are_sent() {
        let sent = || SENT.with(|s| s.take());
        let item = |id, text: &str, tip: &str| TrayItem { id, tip: tip.into(), text: text.into(), low: false, charging: false };
        let mut tray = Tray { hwnd: std::ptr::null_mut(), message: 1, shell: Some(explorer), icons: Vec::new(), notice: None };
        let (none, a, b) = (pick_uid("", |_| false), pick_uid("a", |_| false), pick_uid("b", |_| false));
        let all = NIF_MESSAGE | NIF_ICON | NIF_TIP;
        tray.update(&[], false, 96);
        assert_eq!(sent(), [(NIM_ADD, none, all), (NIM_SETVERSION, none, all)]);
        tray.update(&[item("a", "54", "x"), item("b", "7", "y")], false, 96);
        assert_eq!(sent(), [(NIM_DELETE, none, 0), (NIM_ADD, a, all), (NIM_SETVERSION, a, all), (NIM_ADD, b, all), (NIM_SETVERSION, b, all)]);
        tray.update(&[item("b", "7", "y"), item("a", "54", "x")], false, 96);
        assert_eq!(sent(), []);
        tray.update(&[item("a", "54", "z"), item("b", "8", "y")], false, 96);
        assert_eq!(sent(), [(NIM_MODIFY, a, NIF_TIP), (NIM_MODIFY, b, NIF_ICON)]);
        tray.update(&[item("a", "54", "z")], false, 96);
        assert_eq!(sent(), [(NIM_DELETE, b, 0)]);
        tray.notify("t", "x");
        assert_eq!(sent(), [(NIM_MODIFY, a, NIF_INFO)]);
        drop(tray);
        assert_eq!(sent(), [(NIM_DELETE, a, 0)]);

        let mut tray = Tray { hwnd: std::ptr::null_mut(), message: 1, shell: Some(explorer), icons: Vec::new(), notice: None };
        tray.notify("t", "x");
        tray.notify("t", "x");
        assert_eq!(sent(), [(NIM_ADD, NOTICE, all), (NIM_SETVERSION, NOTICE, all), (NIM_MODIFY, NOTICE, NIF_INFO), (NIM_MODIFY, NOTICE, NIF_INFO)]);
        tray.tidy();
        assert_eq!(sent(), []);
        tray.notice.as_mut().unwrap().1 -= NOTICE_TIME * 2;
        tray.tidy();
        assert_eq!(sent(), [(NIM_DELETE, NOTICE, 0)]);
    }

    static EVENTS: std::sync::Mutex<Vec<LPARAM>> = std::sync::Mutex::new(Vec::new());

    unsafe extern "system" fn record(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
        if msg == WM_APP + 9 {
            EVENTS.lock().unwrap().push(lp);
        }
        DefWindowProcW(hwnd, msg, wp, lp)
    }

    /// Shows real icons for a few seconds: cargo test live_tray -- --ignored
    #[test]
    #[ignore]
    fn live_tray() {
        unsafe {
            let class = crate::install::wide("STATIC");
            let hwnd = CreateWindowExW(
                0, class.as_ptr(), std::ptr::null(), 0, 0, 0, 0, 0, std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null(),
            );
            SetWindowLongPtrW(hwnd, GWLP_WNDPROC, record as *const () as isize);
            let there = |uid: u32| {
                let id = NOTIFYICONIDENTIFIER { cbSize: std::mem::size_of::<NOTIFYICONIDENTIFIER>() as u32, hWnd: hwnd, uID: uid, ..Default::default() };
                Shell_NotifyIconGetRect(&id, &mut std::mem::zeroed()) == 0
            };
            let uids = |t: &Tray| t.icons.iter().map(|i| (i.id.clone(), i.uid)).collect::<Vec<_>>();
            let item = |id, text: &str, low| TrayItem { id, tip: format!("Battery Bar test {text}"), text: text.into(), low, charging: false };
            let mut tray = Tray::new(hwnd, WM_APP + 9);
            tray.update(&[], false, 96);
            let empty = tray.icons[0].uid;
            assert!(tray.icons[0].added && there(empty));
            tray.update(&[item("a", "54", false), item("b", "Low", true)], false, 96);
            let two = uids(&tray);
            assert!(!there(empty) && two.iter().all(|i| there(i.1)));
            tray.update(&[item("a", "53", false), item("b", "Low", true)], true, 120);
            assert!(tray.icons.iter().all(|i| i.added && two.contains(&(i.id.clone(), i.uid))));
            // As after an Explorer restart: the icons are gone and have to come back.
            tray.icons.iter().for_each(|i| tray.remove(i));
            assert!(two.iter().all(|i| !there(i.1)));
            tray.restore();
            assert!(two.iter().all(|i| there(i.1)));
            // The same, but noticed only by the next change.
            tray.icons.iter().for_each(|i| tray.remove(i));
            tray.update(&[item("a", "52", false), item("b", "Empty", true)], false, 96);
            assert!(two.iter().all(|i| there(i.1)));
            std::thread::sleep(std::time::Duration::from_secs(1));
            drop(tray);
            assert!(two.iter().all(|i| !there(i.1)));
            let mut tray = Tray::new(hwnd, WM_APP + 9);
            tray.notify("Battery Bar test", "This goes away by itself");
            assert!(there(NOTICE));
            let end = std::time::Instant::now() + std::time::Duration::from_secs(3);
            while std::time::Instant::now() < end {
                let mut msg: MSG = std::mem::zeroed();
                while PeekMessageW(&mut msg, std::ptr::null_mut(), 0, 0, PM_REMOVE) != 0 {
                    DispatchMessageW(&msg);
                }
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
            // Windows says that the notification appeared, and names the icon in the upper half.
            assert!(EVENTS.lock().unwrap().contains(&(((NOTICE << 16) | NIN_BALLOONSHOW) as LPARAM)));
            drop(tray);
            assert!(!there(NOTICE));
            DestroyWindow(hwnd);
        }
    }

    fn save(name: &str, w: i32, h: i32, px: &[u8]) {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("shots");
        std::fs::create_dir_all(&dir).unwrap();
        let head = header(w, h);
        let mut out = b"BM".to_vec();
        out.extend((54 + px.len() as u32).to_le_bytes());
        out.extend([0; 4]);
        out.extend(54u32.to_le_bytes());
        out.extend(unsafe { std::slice::from_raw_parts(&head as *const _ as *const u8, 40) });
        out.extend(px);
        std::fs::write(dir.join(format!("{name}.bmp")), out).unwrap();
    }
}
