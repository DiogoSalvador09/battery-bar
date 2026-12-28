#![windows_subsystem = "windows"]
//! Battery Bar: battery levels of wireless devices, in the taskbar next to the tray.

mod devices;
mod install;
mod render;

use devices::playstation::WAKE_BLUETOOTH;
use devices::{Charge, Device, Hub, Kind};
use install::wide;
use render::{Canvas, Item, Look};
use std::cell::RefCell;
use std::sync::atomic::{AtomicIsize, Ordering::Relaxed};
use std::sync::mpsc::{channel, RecvTimeoutError, Sender};
use std::sync::Mutex;
use std::time::{Duration, Instant};
use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::Graphics::Gdi::*;
use windows_sys::Win32::System::Console::{AttachConsole, ATTACH_PARENT_PROCESS};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Threading::CreateMutexW;
use windows_sys::Win32::UI::Accessibility::{SetWinEventHook, UnhookWinEvent, HWINEVENTHOOK};
use windows_sys::Win32::UI::HiDpi::*;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::*;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

pub const CLASS: &str = "battery_bar";
const WM_DEVICES: u32 = WM_APP + 1;
const WM_FOREGROUND: u32 = WM_APP + 2;
const WM_MOUSELEAVE: u32 = 0x02A3;
const TIMER_FOLLOW: usize = 1;
const TIMER_ANIMATE: usize = 2;
/// How often to check that we still sit on the taskbar.
const FOLLOW_MS: u32 = 250;
const FRAME_MS: u32 = 15;
/// Devices are asked this often; what Windows already knows is looked up more often.
const FULL_EVERY: Duration = Duration::from_secs(60);
const QUICK_EVERY: Duration = Duration::from_secs(5);
/// Space between the batteries and the tray.
const TRAY_GAP: f32 = 4.0;
const THEME_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize";

const MENU_REFRESH: usize = 1;
const MENU_STARTUP: usize = 2;
const MENU_RESET: usize = 3;
const MENU_QUIT: usize = 4;
const MENU_PLAYSTATION: usize = 5;

static LATEST: Mutex<Vec<Device>> = Mutex::new(Vec::new());

struct Entry {
    device: Device,
    shown: f32,
    leaving: bool,
}

struct App {
    hwnd: HWND,
    card: HWND,
    worker: Sender<()>,
    entries: Vec<Entry>,
    /// False until the first answer, so "no devices" does not flash at start.
    ready: bool,
    light: bool,
    animations: bool,
    /// Edge next to the tray as drawn, moving towards where it should be.
    edge: Option<f32>,
    /// How far the user dragged us away from the tray, in pixels at 100% scaling.
    offset: f32,
    /// Mouse position and offset at the start, and whether it has moved enough to count.
    drag: Option<(i32, f32, bool)>,
    /// Width of the strip as last drawn.
    width: usize,
    /// Tells us at once when this taskbar moves.
    watched: (HWND, HWINEVENTHOOK),
    hover: bool,
    menu_open: bool,
    /// Taskbar area at the last paint.
    bar: Option<Bar>,
    dirty: bool,
    last_frame: Instant,
}

#[derive(Clone, Copy, PartialEq)]
struct Bar {
    left: i32,
    right: i32,
    top: i32,
    height: i32,
    /// The edge of the tray that faces the apps.
    tray: i32,
    /// Right-to-left Windows has the tray on the left.
    mirrored: bool,
    /// Of the monitor the taskbar is on; 96 is 100%.
    dpi: u32,
}

thread_local! {
    static APP: RefCell<Option<App>> = const { RefCell::new(None) };
}

fn with_app<R>(f: impl FnOnce(&mut App) -> R) -> Option<R> {
    // Windows can call back into us while we are inside a call; those are safe to skip.
    APP.with(|a| a.try_borrow_mut().ok()?.as_mut().map(f))
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let has = |a: &str| args.iter().any(|x| x == a);
    unsafe { SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
    if has("--uninstall") {
        return install::uninstall();
    }
    WAKE_BLUETOOTH.store(playstation_file().exists(), Relaxed);
    if has("--list") {
        unsafe { AttachConsole(ATTACH_PARENT_PROCESS) };
        return list();
    }
    if let Some(i) = args.iter().position(|a| a == "--shots") {
        return shots(std::path::Path::new(args.get(i + 1).map_or("shots", |s| s)));
    }
    if install::install_and_start() {
        return;
    }
    unsafe {
        CreateMutexW(std::ptr::null(), 0, wide("Local\\battery-bar-single").as_ptr());
        if GetLastError() == ERROR_ALREADY_EXISTS {
            return;
        }
    }
    run();
}

fn list() {
    let found = Hub::default().read();
    if found.is_empty() {
        println!("No wireless devices found.");
    }
    for d in found {
        println!("{:<44} {:<11} {:>5}{}", d.name, d.kind.word(), d.charge.text(), if d.charging { "  charging" } else { "" });
    }
}

fn run() {
    unsafe {
        let instance = GetModuleHandleW(std::ptr::null());
        let class = wide(CLASS);
        let mut wc: WNDCLASSW = std::mem::zeroed();
        wc.lpfnWndProc = Some(on_message);
        wc.hInstance = instance;
        wc.hCursor = LoadCursorW(std::ptr::null_mut(), IDC_ARROW);
        wc.lpszClassName = class.as_ptr();
        RegisterClassW(&wc);
        let card_class = wide("battery_bar_card");
        wc.lpfnWndProc = Some(DefWindowProcW);
        wc.lpszClassName = card_class.as_ptr();
        RegisterClassW(&wc);
        let style = WS_EX_LAYERED | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TOPMOST;
        let make = |class: &[u16], extra| {
            CreateWindowExW(
                style | extra, class.as_ptr(), wide("Battery Bar").as_ptr(), WS_POPUP, 0, 0, 1, 1,
                std::ptr::null_mut(), std::ptr::null_mut(), instance, std::ptr::null(),
            )
        };
        let hwnd = make(&class, 0);
        let card = make(&card_class, WS_EX_TRANSPARENT);
        if hwnd.is_null() {
            return;
        }
        let (worker, orders) = channel::<()>();
        let target = hwnd as isize;
        std::thread::spawn(move || {
            let mut hub = Hub::default();
            let mut next = Instant::now();
            loop {
                let found = if Instant::now() >= next {
                    next = Instant::now() + FULL_EVERY;
                    hub.read()
                } else {
                    hub.quick()
                };
                *LATEST.lock().unwrap() = found;
                PostMessageW(target as HWND, WM_DEVICES, 0, 0);
                match orders.recv_timeout(QUICK_EVERY) {
                    Ok(()) => {
                        // Plugging one thing in makes Windows send many messages; wait for the last.
                        while orders.recv_timeout(Duration::from_millis(700)).is_ok() {}
                        hub.rescan();
                        next = Instant::now();
                    }
                    Err(RecvTimeoutError::Timeout) => {}
                    Err(RecvTimeoutError::Disconnected) => return,
                }
            }
        });
        let offset = std::fs::read_to_string(offset_file()).ok().and_then(|t| t.trim().parse().ok()).filter(|o: &f32| o.is_finite() && *o > 0.0).unwrap_or(0.0);
        APP.with(|a| {
            *a.borrow_mut() = Some(App {
                hwnd, card, worker, entries: Vec::new(), ready: false, light: light_taskbar(), animations: animations_on(),
                edge: None, offset, drag: None, width: 0, watched: (std::ptr::null_mut(), std::ptr::null_mut()), hover: false, menu_open: false, bar: None, dirty: true, last_frame: Instant::now(),
            })
        });
        FOLLOWER.store(target, Relaxed);
        SetWinEventHook(EVENT_SYSTEM_FOREGROUND, EVENT_SYSTEM_FOREGROUND, std::ptr::null_mut(), Some(on_foreground), 0, 0, WINEVENT_OUTOFCONTEXT);
        SetTimer(hwnd, TIMER_FOLLOW, FOLLOW_MS, None);
        let mut msg: MSG = std::mem::zeroed();
        while GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) > 0 {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}

static FOLLOWER: AtomicIsize = AtomicIsize::new(0);
static TASKBAR: AtomicIsize = AtomicIsize::new(0);

unsafe extern "system" fn on_taskbar_moved(_: HWINEVENTHOOK, _: u32, hwnd: HWND, object: i32, _: i32, _: u32, _: u32) {
    if object == OBJID_WINDOW && hwnd as isize == TASKBAR.load(Relaxed) {
        PostMessageW(FOLLOWER.load(Relaxed) as HWND, WM_FOREGROUND, 0, 0);
    }
}

/// Another window came to the front, maybe the taskbar over us: check right away.
unsafe extern "system" fn on_foreground(_: HWINEVENTHOOK, _: u32, _: HWND, _: i32, _: i32, _: u32, _: u32) {
    PostMessageW(FOLLOWER.load(Relaxed) as HWND, WM_FOREGROUND, 0, 0);
}

fn offset_file() -> std::path::PathBuf {
    install::data_dir().join("offset")
}

fn playstation_file() -> std::path::PathBuf {
    install::data_dir().join("playstation-bluetooth")
}

fn light_taskbar() -> bool {
    install::read_number(THEME_KEY, "SystemUsesLightTheme") == Some(1)
}

fn animations_on() -> bool {
    let mut on: i32 = 1;
    unsafe { SystemParametersInfoW(SPI_GETCLIENTAREAANIMATION, 0, &mut on as *mut i32 as *mut _, 0) };
    on != 0
}

/// The main taskbar, or None when it is hidden behind a fullscreen app or not at an edge we fit on.
fn find_bar() -> Option<(HWND, Bar)> {
    unsafe {
        let bar = FindWindowW(wide("Shell_TrayWnd").as_ptr(), std::ptr::null());
        if bar.is_null() || IsWindowVisible(bar) == 0 {
            return None;
        }
        // Explorer stops keeping the taskbar on top only while something is fullscreen over it.
        if GetWindowLongW(bar, GWL_EXSTYLE) as u32 & WS_EX_TOPMOST == 0 {
            return None;
        }
        let mut r: RECT = std::mem::zeroed();
        if GetWindowRect(bar, &mut r) == 0 || r.right - r.left < r.bottom - r.top {
            return None;
        }
        let tray = FindWindowExW(bar, std::ptr::null_mut(), wide("TrayNotifyWnd").as_ptr(), std::ptr::null());
        let mut t: RECT = std::mem::zeroed();
        if tray.is_null() || GetWindowRect(tray, &mut t) == 0 {
            return None;
        }
        let mirrored = t.left + t.right < r.left + r.right;
        Some((bar, Bar {
            left: r.left, right: r.right, top: r.top, height: r.bottom - r.top,
            tray: if mirrored { t.right } else { t.left }, mirrored, dpi: GetDpiForWindow(bar).max(96),
        }))
    }
}

/// Whether `a` is in front of `b`.
fn is_above(a: HWND, b: HWND) -> bool {
    let mut h = a;
    for _ in 0..200 {
        h = unsafe { GetWindow(h, GW_HWNDNEXT) };
        if h == b {
            return true;
        }
        if h.is_null() {
            return false;
        }
    }
    false
}

fn show_canvas(hwnd: HWND, c: &Canvas, x: i32, y: i32) {
    unsafe {
        let mem = CreateCompatibleDC(std::ptr::null_mut());
        let (bmp, bits) = render::bitmap(mem, c.w, c.h);
        if !bits.is_null() {
            let src = c.to_bgra_premul();
            std::ptr::copy_nonoverlapping(src.as_ptr(), bits, src.len());
            let old = SelectObject(mem, bmp as HGDIOBJ);
            let blend = BLENDFUNCTION { BlendOp: AC_SRC_OVER as u8, BlendFlags: 0, SourceConstantAlpha: 255, AlphaFormat: AC_SRC_ALPHA as u8 };
            UpdateLayeredWindow(
                hwnd, std::ptr::null_mut(), &POINT { x, y }, &SIZE { cx: c.w as i32, cy: c.h as i32 }, mem,
                &POINT { x: 0, y: 0 }, 0, &blend, ULW_ALPHA,
            );
            SelectObject(mem, old);
            DeleteObject(bmp as HGDIOBJ);
        }
        DeleteDC(mem);
    }
}

fn bring_to_top(hwnd: HWND) {
    unsafe { SetWindowPos(hwnd, HWND_TOPMOST, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOOWNERZORDER | SWP_SHOWWINDOW) };
}

impl App {
    /// Takes in the latest readings; new devices slide in, missing ones slide out.
    fn update(&mut self) {
        let latest = LATEST.lock().unwrap().clone();
        for e in &mut self.entries {
            match latest.iter().find(|d| d.id == e.device.id) {
                Some(d) => {
                    // A sleeping device fades with time, so it is always redrawn.
                    self.dirty |= e.device != *d || d.asleep.is_some();
                    e.device = d.clone();
                    e.leaving = false;
                }
                None => e.leaving = true,
            }
        }
        for (i, d) in latest.iter().enumerate() {
            if !self.entries.iter().any(|e| e.device.id == d.id) {
                let at = i.min(self.entries.len());
                self.entries.insert(at, Entry { device: d.clone(), shown: 0.0, leaving: false });
            }
        }
        self.dirty |= !self.ready;
        self.ready = true;
        self.start_moving();
        self.follow();
        if self.hover && !self.menu_open && !matches!(self.drag, Some((_, _, true))) {
            self.show_card();
        }
    }

    fn moving(&self) -> bool {
        self.entries.iter().any(|e| e.leaving || e.shown < 1.0)
            || self.bar.zip(self.edge).is_some_and(|(b, r)| (r - self.goal(b)).abs() > 0.5)
    }

    fn start_moving(&mut self) {
        if self.moving() {
            self.last_frame = Instant::now();
            unsafe { SetTimer(self.hwnd, TIMER_ANIMATE, FRAME_MS, None) };
        }
    }

    fn animate(&mut self) {
        let dt = if self.animations { self.last_frame.elapsed().as_secs_f32().min(0.1) } else { 10.0 };
        self.last_frame = Instant::now();
        for e in &mut self.entries {
            let step = dt / 0.28;
            e.shown = (e.shown + if e.leaving { -step } else { step }).clamp(0.0, 1.0);
        }
        self.entries.retain(|e| !e.leaving || e.shown > 0.0);
        if let (Some(bar), Some(r)) = (self.bar, self.edge) {
            let goal = self.goal(bar);
            let next = goal + (r - goal) * (-dt * 16.0).exp();
            self.edge = Some(if (next - goal).abs() < 0.5 { goal } else { next });
        }
        if !self.moving() {
            unsafe { KillTimer(self.hwnd, TIMER_ANIMATE) };
        }
        self.dirty = true;
        self.follow();
    }

    fn scale(&self) -> f32 {
        self.bar.map_or(1.0, |b| b.dpi as f32 / 96.0)
    }

    /// Where our edge next to the tray belongs. Never so far away that we leave the taskbar.
    fn goal(&self, bar: Bar) -> f32 {
        let s = bar.dpi as f32 / 96.0;
        let room = ((bar.tray - if bar.mirrored { bar.right } else { bar.left }).abs() as f32 - self.width as f32).max(0.0);
        let away = (TRAY_GAP * s + self.offset * s).min(room);
        bar.tray as f32 + if bar.mirrored { away } else { -away }
    }

    fn hide(&mut self) {
        unsafe {
            if IsWindowVisible(self.hwnd) != 0 {
                ShowWindow(self.hwnd, SW_HIDE);
            }
            ShowWindow(self.card, SW_HIDE);
        }
        self.hover = false;
        self.dirty = true;
    }

    /// Keeps us on the taskbar: same place, in front of it, redrawn when something changed.
    fn follow(&mut self) {
        if !self.ready || self.menu_open {
            return;
        }
        let Some((taskbar, bar)) = find_bar() else { return self.hide() };
        if self.watched.0 != taskbar {
            self.watch(taskbar);
        }
        if self.bar != Some(bar) {
            self.dirty = true;
            let same_bar = self.bar.is_some_and(|b| (b.left, b.height, b.dpi, b.mirrored) == (bar.left, bar.height, bar.dpi, bar.mirrored));
            self.bar = Some(bar);
            if same_bar && self.edge.is_some() {
                self.start_moving(); // tray icons came or went
            } else {
                self.edge = Some(self.goal(bar));
            }
        }
        if self.dirty {
            self.paint(bar);
            self.dirty = false;
        }
        if unsafe { IsWindowVisible(self.hwnd) } == 0 || !is_above(self.hwnd, taskbar) {
            bring_to_top(self.hwnd);
        }
    }

    /// Explorer moves the taskbar when it hides by itself; follow it without waiting for the timer.
    fn watch(&mut self, taskbar: HWND) {
        unsafe {
            if !self.watched.1.is_null() {
                UnhookWinEvent(self.watched.1);
            }
            TASKBAR.store(taskbar as isize, Relaxed);
            let mut process = 0u32;
            let thread = GetWindowThreadProcessId(taskbar, &mut process);
            let hook = SetWinEventHook(
                EVENT_OBJECT_LOCATIONCHANGE, EVENT_OBJECT_LOCATIONCHANGE, std::ptr::null_mut(), Some(on_taskbar_moved), process, thread, WINEVENT_OUTOFCONTEXT,
            );
            self.watched = (taskbar, hook);
        }
    }

    fn paint(&mut self, bar: Bar) {
        let items: Vec<Item> = self.entries.iter().map(|e| Item { device: &e.device, shown: e.shown }).collect();
        let look = Look { scale: self.scale(), height: bar.height.max(1) as usize, light: self.light, hover: self.hover };
        let c = render::strip(&items, &look);
        self.width = c.w;
        let edge = self.edge.unwrap_or_else(|| self.goal(bar)).round() as i32;
        let x = if bar.mirrored { edge } else { edge - c.w as i32 };
        show_canvas(self.hwnd, &c, x.min(bar.right - c.w as i32).max(bar.left), bar.top);
    }

    fn show_card(&self) {
        let s = self.scale();
        let devices: Vec<&Device> = self.entries.iter().filter(|e| !e.leaving).map(|e| &e.device).collect();
        let c = render::card(&devices, s, self.light);
        unsafe {
            let mut r: RECT = std::mem::zeroed();
            GetWindowRect(self.hwnd, &mut r);
            let mut mi: MONITORINFO = std::mem::zeroed();
            mi.cbSize = std::mem::size_of::<MONITORINFO>() as u32;
            GetMonitorInfoW(MonitorFromWindow(self.hwnd, MONITOR_DEFAULTTONEAREST), &mut mi);
            let (screen, m) = (mi.rcMonitor, (render::CARD_MARGIN * s) as i32);
            let gap = (8.0 * s) as i32;
            let x = ((r.left + r.right - c.w as i32) / 2).clamp(screen.left + gap - m, (screen.right - gap + m - c.w as i32).max(screen.left));
            // Above the taskbar, or below it when it is at the top of the screen.
            let above = r.top - gap - c.h as i32 + m;
            let y = if above + m >= screen.top { above } else { r.bottom + gap - m };
            show_canvas(self.card, &c, x, y);
        }
        bring_to_top(self.card);
    }

    fn set_hover(&mut self, on: bool) {
        if self.hover == on {
            return;
        }
        self.hover = on;
        self.dirty = true;
        self.follow();
        if on {
            self.show_card();
        } else {
            unsafe { ShowWindow(self.card, SW_HIDE) };
        }
    }

    fn mouse_moved(&mut self) {
        let mut p = POINT { x: 0, y: 0 };
        unsafe { GetCursorPos(&mut p) };
        if let (Some((from, start, moved)), Some(bar)) = (self.drag, self.bar) {
            if moved || (p.x - from).abs() > 4 {
                self.drag = Some((from, start, true));
                unsafe { ShowWindow(self.card, SW_HIDE) };
                let s = self.scale();
                let moved = (from - p.x) as f32 / s * if bar.mirrored { -1.0 } else { 1.0 };
                let room = ((bar.tray - if bar.mirrored { bar.right } else { bar.left }).abs() - self.width as i32).max(0) as f32 / s;
                self.offset = (start + moved).clamp(0.0, room);
                self.edge = Some(self.goal(bar));
                self.dirty = true;
                self.follow();
            }
            return;
        }
        if !self.hover {
            unsafe {
                let mut t = TRACKMOUSEEVENT { cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE, hwndTrack: self.hwnd, dwHoverTime: 0 };
                TrackMouseEvent(&mut t);
            }
            self.set_hover(true);
        }
    }

    fn end_drag(&mut self) {
        if let Some((_, _, true)) = self.drag.take() {
            let _ = std::fs::write(offset_file(), self.offset.to_string());
        }
    }
}

/// Runs the right-click menu. Not inside `with_app`: messages keep arriving while it is open.
fn open_menu(hwnd: HWND) {
    let offset = with_app(|a| {
        a.menu_open = true;
        unsafe { ShowWindow(a.card, SW_HIDE) };
        a.offset
    });
    let Some(offset) = offset else { return };
    let choice = unsafe {
        let menu = CreatePopupMenu();
        let add = |flags, id, label: &str| AppendMenuW(menu, flags, id, wide(label).as_ptr());
        add(MF_STRING, MENU_REFRESH, "Refresh now");
        if offset != 0.0 {
            add(MF_STRING, MENU_RESET, "Move back next to the tray");
        }
        let checked = if install::starts_with_windows() { MF_CHECKED } else { 0 };
        add(MF_STRING | checked, MENU_STARTUP, "Start with Windows");
        let checked = if WAKE_BLUETOOTH.load(Relaxed) { MF_CHECKED } else { 0 };
        add(MF_STRING | checked, MENU_PLAYSTATION, "Read PlayStation controllers over Bluetooth");
        AppendMenuW(menu, MF_SEPARATOR, 0, std::ptr::null());
        add(MF_STRING, MENU_QUIT, "Quit Battery Bar");
        let mut p = POINT { x: 0, y: 0 };
        GetCursorPos(&mut p);
        // Needed so the menu closes when the user clicks somewhere else.
        SetForegroundWindow(hwnd);
        let choice = TrackPopupMenu(menu, TPM_RETURNCMD | TPM_NONOTIFY | TPM_RIGHTBUTTON | TPM_BOTTOMALIGN, p.x, p.y, 0, hwnd, std::ptr::null());
        DestroyMenu(menu);
        choice as usize
    };
    with_app(|a| {
        a.menu_open = false;
        a.hover = false;
        a.dirty = true;
        match choice {
            MENU_REFRESH => drop(a.worker.send(())),
            MENU_RESET => {
                a.offset = 0.0;
                let _ = std::fs::remove_file(offset_file());
                a.start_moving();
            }
            MENU_PLAYSTATION => {
                let on = !WAKE_BLUETOOTH.fetch_not(Relaxed);
                let _ = if on { std::fs::write(playstation_file(), "on") } else { std::fs::remove_file(playstation_file()) };
                let _ = a.worker.send(());
            }
            MENU_STARTUP => install::set_start_with_windows(!install::starts_with_windows()),
            _ => {}
        }
        a.follow();
    });
    if choice == MENU_QUIT {
        unsafe { DestroyWindow(hwnd) };
    }
}

unsafe extern "system" fn on_message(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_DEVICES => drop(with_app(App::update)),
        WM_FOREGROUND => drop(with_app(App::follow)),
        WM_TIMER if wp == TIMER_FOLLOW => drop(with_app(App::follow)),
        WM_TIMER if wp == TIMER_ANIMATE => drop(with_app(App::animate)),
        // Something was plugged in, removed, paired or turned on.
        WM_DEVICECHANGE => {
            with_app(|a| a.worker.send(()));
            return 1;
        }
        WM_POWERBROADCAST => {
            with_app(|a| a.worker.send(()));
            return 1;
        }
        WM_SETTINGCHANGE | WM_DPICHANGED | WM_DISPLAYCHANGE => {
            with_app(|a| {
                a.light = light_taskbar();
                a.animations = animations_on();
                a.dirty = true;
                a.follow();
            });
        }
        WM_MOUSEMOVE => drop(with_app(App::mouse_moved)),
        WM_MOUSELEAVE => drop(with_app(|a| if a.drag.is_none() && !a.menu_open { a.set_hover(false) })),
        WM_LBUTTONDOWN => {
            let mut p = POINT { x: 0, y: 0 };
            GetCursorPos(&mut p);
            SetCapture(hwnd);
            with_app(|a| a.drag = Some((p.x, a.offset, false)));
        }
        WM_LBUTTONUP => {
            with_app(App::end_drag);
            ReleaseCapture();
        }
        WM_CAPTURECHANGED => drop(with_app(App::end_drag)),
        WM_RBUTTONUP => open_menu(hwnd),
        WM_MOUSEACTIVATE => return MA_NOACTIVATE as LRESULT,
        WM_DESTROY => PostQuitMessage(0),
        _ => return DefWindowProcW(hwnd, msg, wp, lp),
    }
    0
}

/// Renders every state to PNG files, to check the design and for the README.
fn shots(dir: &std::path::Path) {
    let _ = std::fs::create_dir_all(dir);
    let dev = |name: &str, kind, charge, charging, asleep_min: u64| Device {
        id: format!("{}{name}", if name.contains("WH-") { "bluetooth:" } else if name.contains("DualSense") { "sony:" } else { "" }), name: name.into(), kind, charge, charging,
        asleep: (asleep_min > 0).then(|| Instant::now().checked_sub(Duration::from_secs(asleep_min * 60)).unwrap_or_else(Instant::now)),
    };
    use Charge::*;
    let normal = [
        dev("SteelSeries Arctis Nova 7", Kind::Headset, Percent(82), false, 0),
        dev("Logitech PRO X2 SUPERSTRIKE", Kind::Mouse, Percent(54), false, 0),
        dev("DualSense controller", Kind::Controller, Percent(35), false, 0),
    ];
    let mixed = [
        dev("WH-1000XM5", Kind::Headset, Percent(12), false, 0),
        dev("Razer DeathAdder V3 HyperSpeed Wireless Edition", Kind::Mouse, Percent(47), true, 0),
        dev("Logitech MX Keys", Kind::Keyboard, Percent(100), false, 95),
        dev("Xbox controller", Kind::Controller, Step(2), false, 0),
        dev("Phone", Kind::Phone, Percent(66), false, 0),
        dev("Surface Pen", Kind::Pen, Percent(8), false, 0),
    ];
    let backs: [(&str, [u32; 2], bool); 4] = [
        ("dark", [0x101012, 0x18181B], false), ("red", [0x2A0008, 0x9A0A28], false),
        ("grey", [0x707070, 0x969696], false), ("light", [0xF3F3F3, 0xE8EEF5], true),
    ];
    for scale in [1.0f32, 1.5, 4.0] {
        for (name, back, light) in backs {
            let mut y = 0;
            let height = (if scale == 1.0 { 36.0 } else { 48.0 } * scale) as usize;
            let rows: Vec<Canvas> = [&normal[..], &mixed[..], &[]]
                .iter()
                .enumerate()
                .map(|(i, set)| {
                    let items: Vec<Item> = set.iter().map(|device| Item { device, shown: 1.0 }).collect();
                    render::strip(&items, &Look { scale, height, light, hover: i == 0 && scale == 1.5 })
                })
                .collect();
            let w = rows.iter().map(|c| c.w).max().unwrap_or(1) + 16;
            let parts: Vec<_> = rows.iter().map(|c| { let p = (c, 8, y); y += height; p }).collect();
            let _ = render::save_on(&parts, w, height * rows.len(), back, &dir.join(format!("strip-{name}-{scale}x.png")));
        }
    }
    for (name, back, light) in [backs[1], backs[3]] {
        let sets: Vec<Canvas> = [&normal[..], &mixed[..], &[]].iter().map(|s| render::card(&s.iter().collect::<Vec<_>>(), 2.0, light)).collect();
        let (w, h) = (sets.iter().map(|c| c.w).sum(), sets.iter().map(|c| c.h).max().unwrap_or(1));
        let mut x = 0;
        let parts: Vec<_> = sets.iter().map(|c| { let p = (c, x, 0); x += c.w; p }).collect();
        let _ = render::save_on(&parts, w, h, back, &dir.join(format!("card-{name}.png")));
    }
}
