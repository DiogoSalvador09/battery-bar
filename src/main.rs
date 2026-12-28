#![windows_subsystem = "windows"]
//! Battery Bar: battery levels of wireless devices, in the taskbar next to the tray.

mod devices;
mod install;
mod panel;
mod render;
mod settings;
mod shortcut;
mod tray;

use devices::playstation::WAKE_BLUETOOTH;
use devices::{Device, Hub};
use install::wide;
use tray::{Tray, TrayItem};
use render::{Canvas, Item, Look};
use settings::{Place, Settings};
use std::cell::RefCell;
use std::sync::atomic::{AtomicIsize, AtomicU32, Ordering::Relaxed};
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender};
use std::sync::Mutex;
use std::time::{Duration, Instant};
use windows_sys::w;
use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::Graphics::Gdi::*;
use windows_sys::Win32::System::Console::{AttachConsole, ATTACH_PARENT_PROCESS};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Threading::CreateMutexW;
use windows_sys::Win32::UI::Accessibility::{SetWinEventHook, UnhookWinEvent, HWINEVENTHOOK};
use windows_sys::Win32::UI::HiDpi::*;
use windows_sys::Win32::UI::Input::Ime::ImmDisableIME;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::*;
use windows_sys::Win32::UI::Shell::NIN_SELECT;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

pub const CLASS: &str = "battery_bar";
const WM_DEVICES: u32 = WM_APP + 1;
const WM_FOREGROUND: u32 = WM_APP + 2;
/// The settings window changed something; wparam says what.
const WM_PANEL: u32 = WM_APP + 3;
const WM_TRAY: u32 = WM_APP + 4;
/// The user opened the app while it was already running.
const WM_OPEN: u32 = WM_APP + 5;
/// A tray icon picked with the keyboard.
const NIN_KEYSELECT: u32 = NIN_SELECT | 1;
const WM_MOUSELEAVE: u32 = 0x02A3;
const TIMER_FOLLOW: usize = 1;
const TIMER_ANIMATE: usize = 2;
const TIMER_NOTICE: usize = 3;
/// A little longer than a notification's own icon stays.
const NOTICE_MS: u32 = 16_000;
/// How often to check that we still sit on the taskbar: often for a moment after something
/// moved, then rarely, at a time that suits Windows.
const FOLLOW_MS: u32 = 250;
const BUSY_FOR: Duration = Duration::from_secs(2);
const CALM_MS: u32 = 1000;
const CALM_SLACK_MS: u32 = 300;
const FRAME_MS: u32 = 15;
/// Devices are asked this often; what Windows already knows is looked up more often.
const FULL_EVERY: Duration = Duration::from_secs(60);
const QUICK_EVERY: Duration = Duration::from_secs(5);
/// Space between the batteries and the tray.
const TRAY_GAP: f32 = 4.0;
const THEME_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize";

const MENU_TASKBAR: usize = 1;
const MENU_TRAY: usize = 2;
const MENU_HIDE: usize = 3;
const MENU_REFRESH: usize = 4;
const MENU_SETTINGS: usize = 5;
const MENU_QUIT: usize = 6;

/// Reading takes little stack, so the worker gets less than the usual 2 MB.
const WORKER_STACK: usize = 256 * 1024;

static LATEST: Mutex<Vec<Device>> = Mutex::new(Vec::new());

struct Entry {
    device: Device,
    shown: f32,
    leaving: bool,
}

/// What the worker can be told.
enum Order {
    /// Look for new devices and read them all. Ignored while paused.
    Read,
    /// The same, but also forget sleeping devices, which may be gone for good.
    Forget,
    /// Start or pause. A paused worker sleeps until told to run.
    Run(bool),
}

struct App {
    hwnd: HWND,
    card: HWND,
    worker: Sender<Order>,
    entries: Vec<Entry>,
    /// False until the first answer, so "no devices" does not flash at start.
    ready: bool,
    light: bool,
    animations: bool,
    /// Edge next to the tray as drawn, moving towards where it should be.
    edge: Option<f32>,
    settings: Settings,
    /// Only there while it shows something.
    tray: Option<Tray>,
    /// Devices the user has been told are low.
    warned: Vec<String>,
    /// Width of the strip as last drawn.
    width: usize,
    /// Off means no timers, no hooks and nothing on screen.
    following: bool,
    /// Check often until then; None while calm.
    busy_until: Option<Instant>,
    /// Tells us at once when another window comes to the front.
    front: HWINEVENTHOOK,
    /// Tells us at once when this taskbar moves; the bool says whether it hides by itself.
    watched: (HWND, bool, HWINEVENTHOOK),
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
    let settings = Settings::load(&install::data_dir());
    WAKE_BLUETOOTH.store(settings.playstation_bluetooth, Relaxed);
    if has("--list") {
        unsafe { AttachConsole(ATTACH_PARENT_PROCESS) };
        return list();
    }
    if has("--licenses") {
        unsafe { AttachConsole(ATTACH_PARENT_PROCESS) };
        return println!("{}", include_str!("../THIRD-PARTY.txt"));
    }
    #[cfg(feature = "shots")]
    if let Some(i) = args.iter().position(|a| a == "--shots") {
        return shots(std::path::Path::new(args.get(i + 1).map_or("shots", |s| s)));
    }
    if install::install_and_start(settings.place != Place::Hidden) {
        return;
    }
    unsafe {
        CreateMutexW(std::ptr::null(), 0, wide("Local\\battery-bar-single").as_ptr());
        if GetLastError() == ERROR_ALREADY_EXISTS {
            let running = FindWindowW(wide(CLASS).as_ptr(), std::ptr::null());
            if !running.is_null() && !has(install::BACKGROUND) {
                let mut process = 0u32;
                GetWindowThreadProcessId(running, &mut process);
                AllowSetForegroundWindow(process); // so its settings window may come to the front
                PostMessageW(running, WM_OPEN, 0, 0);
            }
            return;
        }
    }
    run(settings, !has(install::BACKGROUND));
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

/// `opened` by the user, not by Windows or the installer: show the settings.
fn run(settings: Settings, opened: bool) {
    unsafe {
        ImmDisableIME(u32::MAX); // nothing here takes typing, so don't load text input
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
        let (worker, orders) = channel();
        let target = hwnd as isize;
        let started = std::thread::Builder::new().stack_size(WORKER_STACK).spawn(move || work(target as HWND, orders));
        if started.is_err() {
            return;
        }
        TASKBAR_CREATED.store(RegisterWindowMessageW(w!("TaskbarCreated")), Relaxed);
        APP.with(|a| {
            *a.borrow_mut() = Some(App {
                hwnd, card, worker, entries: Vec::new(), ready: false, light: light_taskbar(), animations: animations_on(),
                edge: None, settings: settings.clone(), tray: None, warned: Vec::new(), width: 0, following: false, busy_until: None, front: std::ptr::null_mut(), watched: (std::ptr::null_mut(), false, std::ptr::null_mut()),
                hover: false, menu_open: false, bar: None, dirty: true, last_frame: Instant::now(),
            })
        });
        FOLLOWER.store(target, Relaxed);
        with_app(|a| {
            a.apply(settings);
        });
        if opened {
            open_settings();
        }
        let mut msg: MSG = std::mem::zeroed();
        while GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) > 0 {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}

/// Reads the devices in the background and tells the window when something changed.
fn work(window: HWND, orders: Receiver<Order>) {
    let mut hub = Hub::default();
    let mut next = Instant::now();
    let mut running = false;
    loop {
        while !running {
            match orders.recv() {
                Ok(Order::Run(on)) => running = on,
                Ok(_) => {}
                Err(_) => return,
            }
            hub.rescan(); // anything can have changed during a pause
            next = Instant::now();
        }
        let full = Instant::now() >= next;
        let found = if full {
            next = Instant::now() + FULL_EVERY;
            hub.read()
        } else {
            hub.quick()
        };
        let mut latest = LATEST.lock().unwrap();
        // Sleeping devices fade with time, so a full read always counts as news.
        if full || *latest != found {
            *latest = found;
            unsafe { PostMessageW(window, WM_DEVICES, 0, 0) };
        }
        drop(latest);
        match orders.recv_timeout(QUICK_EVERY) {
            Ok(Order::Run(on)) => running = on,
            Ok(order) => {
                let mut forget = matches!(order, Order::Forget);
                // Plugging one thing in makes Windows send many messages; wait for the last.
                while let Ok(order) = orders.recv_timeout(Duration::from_millis(700)) {
                    match order {
                        Order::Run(on) => running = on,
                        Order::Forget => forget = true,
                        Order::Read => {}
                    }
                }
                if forget {
                    hub = Hub::default();
                }
                hub.rescan();
                next = Instant::now();
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return,
        }
    }
}

static FOLLOWER: AtomicIsize = AtomicIsize::new(0);
static TASKBAR: AtomicIsize = AtomicIsize::new(0);
/// The message Explorer sends when it has started again.
static TASKBAR_CREATED: AtomicU32 = AtomicU32::new(u32::MAX);

unsafe extern "system" fn on_taskbar_changed(_: HWINEVENTHOOK, event: u32, hwnd: HWND, object: i32, _: i32, _: u32, _: u32) {
    let moved = object == OBJID_WINDOW && hwnd as isize == TASKBAR.load(Relaxed);
    // Explorer put a window in front or behind, as it does with the taskbar around fullscreen apps.
    let restacked = event == EVENT_OBJECT_REORDER && hwnd == GetDesktopWindow();
    if moved || restacked {
        PostMessageW(FOLLOWER.load(Relaxed) as HWND, WM_FOREGROUND, 0, 0);
    }
}

/// Another window came to the front, maybe the taskbar over us: check right away.
unsafe extern "system" fn on_foreground(_: HWINEVENTHOOK, _: u32, _: HWND, _: i32, _: i32, _: u32, _: u32) {
    PostMessageW(FOLLOWER.load(Relaxed) as HWND, WM_FOREGROUND, 0, 0);
}

fn light_taskbar() -> bool {
    install::read_number(THEME_KEY, "SystemUsesLightTheme") == Some(1)
}

fn animations_on() -> bool {
    let mut on: i32 = 1;
    unsafe { SystemParametersInfoW(SPI_GETCLIENTAREAANIMATION, 0, &mut on as *mut i32 as *mut _, 0) };
    on != 0
}

/// The main taskbar and its tray; either can be null while Explorer restarts.
fn find_taskbar() -> (HWND, HWND) {
    unsafe {
        let bar = FindWindowW(w!("Shell_TrayWnd"), std::ptr::null());
        let tray = if bar.is_null() { bar } else { FindWindowExW(bar, std::ptr::null_mut(), w!("TrayNotifyWnd"), std::ptr::null()) };
        (bar, tray)
    }
}

/// Where the taskbar is, or None when it is hidden, behind a fullscreen app or not at an edge we fit on.
fn measure(taskbar: HWND, tray: HWND) -> Option<Bar> {
    unsafe {
        // Explorer stops keeping the taskbar on top only while something is fullscreen over it.
        if IsWindowVisible(taskbar) == 0 || GetWindowLongW(taskbar, GWL_EXSTYLE) as u32 & WS_EX_TOPMOST == 0 {
            return None;
        }
        let mut r: RECT = std::mem::zeroed();
        let mut t: RECT = std::mem::zeroed();
        if GetWindowRect(taskbar, &mut r) == 0 || GetWindowRect(tray, &mut t) == 0 {
            return None;
        }
        if r.right - r.left < r.bottom - r.top || !mostly_on(&r, &screen_of(&r).rcMonitor) {
            return None;
        }
        let mirrored = t.left + t.right < r.left + r.right;
        Some(Bar {
            left: r.left, right: r.right, top: r.top, height: r.bottom - r.top,
            tray: if mirrored { t.right } else { t.left }, mirrored, dpi: GetDpiForWindow(taskbar).max(96),
        })
    }
}

/// The monitor a taskbar belongs to. A hidden one lies mostly on the monitor below or above,
/// so the main monitor is tried first.
fn screen_of(bar: &RECT) -> MONITORINFO {
    unsafe {
        let mut mi: MONITORINFO = std::mem::zeroed();
        mi.cbSize = std::mem::size_of::<MONITORINFO>() as u32;
        GetMonitorInfoW(MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY), &mut mi);
        if bar.left < mi.rcMonitor.left || bar.right > mi.rcMonitor.right {
            GetMonitorInfoW(MonitorFromRect(bar, MONITOR_DEFAULTTONEAREST), &mut mi);
        }
        mi
    }
}

/// Whether the taskbar hides by itself: then it takes no room away from other windows.
fn hides_itself(taskbar: HWND) -> bool {
    let mut r: RECT = unsafe { std::mem::zeroed() };
    unsafe { GetWindowRect(taskbar, &mut r) };
    let mi = screen_of(&r);
    (mi.rcWork.top, mi.rcWork.bottom) == (mi.rcMonitor.top, mi.rcMonitor.bottom)
}

/// Whether at least half of the taskbar's height is on this screen; less means it hid itself.
fn mostly_on(bar: &RECT, screen: &RECT) -> bool {
    (bar.bottom.min(screen.bottom) - bar.top.max(screen.top)) * 2 >= bar.bottom - bar.top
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
            std::ptr::copy_nonoverlapping(c.px.as_ptr(), bits as *mut [u8; 4], c.px.len());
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
    /// Takes over changed settings, saves them and shows the batteries where they belong.
    fn apply(&mut self, new: Settings) {
        let (old, place) = (self.settings.place, new.place);
        if WAKE_BLUETOOTH.swap(new.playstation_bluetooth, Relaxed) != new.playstation_bluetooth {
            let _ = self.worker.send(Order::Read);
        }
        new.save(&install::data_dir());
        self.settings = new;
        self.dirty = true;
        // Nothing to read for while hidden, except when the settings window lists the devices.
        let _ = self.worker.send(Order::Run(place != Place::Hidden || panel::is_open()));
        self.set_following(place == Place::Taskbar);
        // In the taskbar it may still hold a notification, which `end_notice` takes away.
        if place == Place::Hidden || (old == Place::Tray && place != Place::Tray) {
            self.tray = None;
        }
        self.update();
    }

    fn visible(&self) -> Vec<Device> {
        LATEST.lock().unwrap().iter().filter(|d| !self.settings.hides(d)).cloned().collect()
    }

    fn new_readings(&mut self) {
        self.dirty |= !self.ready;
        self.ready = true;
        if self.settings.place == Place::Hidden && !panel::is_open() {
            let _ = self.worker.send(Order::Run(false)); // the settings window has closed
        }
        self.warn();
        self.update();
    }

    /// Tells the user once about each battery that got low.
    fn warn(&mut self) {
        if !self.settings.notify || self.settings.place == Place::Hidden {
            return self.warned.clear();
        }
        let low = self.settings.low;
        let devices = self.visible();
        // A little above the limit, so a reading that goes up and down does not warn twice.
        self.warned.retain(|id| devices.iter().find(|d| d.id == *id).is_none_or(|d| d.asleep.is_some() || (!d.charging && d.charge.is_low(low + 3))));
        for d in devices {
            // Not from an old reading: a sleeping device may be charging.
            if d.asleep.is_none() && !d.charging && d.charge.is_low(low) && !self.warned.contains(&d.id) {
                self.tray_icons().notify(&format!("{} is low", d.name), &format!("Battery: {}", d.charge.text()));
                unsafe { SetTimer(self.hwnd, TIMER_NOTICE, NOTICE_MS, None) };
                self.warned.push(d.id);
            }
        }
    }

    fn tray_icons(&mut self) -> &mut Tray {
        let hwnd = self.hwnd;
        self.tray.get_or_insert_with(|| Tray::new(hwnd, WM_TRAY))
    }

    fn end_notice(&mut self) {
        unsafe { KillTimer(self.hwnd, TIMER_NOTICE) };
        if self.settings.place == Place::Tray {
            self.tray_icons().tidy();
        } else {
            self.tray = None;
        }
    }

    fn update_tray(&mut self, devices: &[Device]) {
        let low = self.settings.low;
        let items: Vec<TrayItem> = devices
            .iter()
            .map(|d| {
                let text = d.charge.text();
                let state = [text.as_str(), if d.charging { "charging" } else { "" }].iter().filter(|t| !t.is_empty()).copied().collect::<Vec<_>>().join(", ");
                TrayItem { id: &d.id, tip: format!("{}: {state}", d.name), low: d.charge.is_low(low), charging: d.charging, text }
            })
            .collect();
        let (light, dpi) = (self.light, unsafe { GetDpiForWindow(find_taskbar().0) }.max(96));
        self.tray_icons().update(&items, light, dpi);
    }

    /// Takes in the latest readings; new devices slide in, missing ones slide out.
    fn update(&mut self) {
        if !self.ready || self.settings.place == Place::Hidden {
            return;
        }
        let latest = self.visible();
        if self.settings.place == Place::Tray {
            return self.update_tray(&latest);
        }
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
        self.start_moving();
        self.follow();
        if self.hover && !self.menu_open {
            self.show_card();
        }
    }

    fn moving(&self) -> bool {
        self.entries.iter().any(|e| e.leaving || e.shown < 1.0)
            || self.bar.zip(self.edge).is_some_and(|(b, r)| (r - self.goal(b)).abs() > 0.5)
    }

    fn start_moving(&mut self) {
        if self.following && self.moving() {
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

    /// Where our edge next to the tray belongs: right against it.
    fn goal(&self, bar: Bar) -> f32 {
        let gap = TRAY_GAP * bar.dpi as f32 / 96.0;
        bar.tray as f32 + if bar.mirrored { gap } else { -gap }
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

    /// Starts or stops everything that keeps us on the taskbar.
    fn set_following(&mut self, on: bool) {
        if self.following == on {
            return;
        }
        self.following = on;
        unsafe {
            if on {
                self.front = SetWinEventHook(EVENT_SYSTEM_FOREGROUND, EVENT_SYSTEM_FOREGROUND, std::ptr::null_mut(), Some(on_foreground), 0, 0, WINEVENT_OUTOFCONTEXT);
                self.start_moving();
                return self.wake();
            }
            UnhookWinEvent(self.front);
            self.watch(std::ptr::null_mut(), false);
            KillTimer(self.hwnd, TIMER_FOLLOW);
            KillTimer(self.hwnd, TIMER_ANIMATE);
        }
        (self.busy_until, self.bar, self.edge) = (None, None, None);
        self.entries.clear();
        self.hide();
    }

    /// Something moved or came to the front: look now, and often for a moment.
    fn wake(&mut self) {
        if !self.following {
            return;
        }
        if self.busy_until.is_none() {
            unsafe { SetTimer(self.hwnd, TIMER_FOLLOW, FOLLOW_MS, None) };
        }
        self.busy_until = Some(Instant::now() + BUSY_FOR);
        self.follow();
    }

    fn tick(&mut self) {
        if self.busy_until.is_some_and(|t| Instant::now() >= t) {
            self.busy_until = None;
            unsafe { SetCoalescableTimer(self.hwnd, TIMER_FOLLOW, CALM_MS, None, CALM_SLACK_MS) };
        }
        self.follow();
    }

    /// Keeps us on the taskbar: same place, in front of it, redrawn when something changed.
    fn follow(&mut self) {
        if !self.following || !self.ready || self.menu_open {
            return;
        }
        let (taskbar, tray) = find_taskbar();
        let hides = hides_itself(taskbar);
        if (self.watched.0, self.watched.1) != (taskbar, hides) {
            self.watch(taskbar, hides);
        }
        let Some(bar) = measure(taskbar, tray) else { return self.hide() };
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

    /// Follows the taskbar without waiting for the timer when fullscreen apps cover it or it
    /// hides by itself. Null stops watching.
    fn watch(&mut self, taskbar: HWND, hides: bool) {
        unsafe {
            if !self.watched.2.is_null() {
                UnhookWinEvent(self.watched.2);
            }
            TASKBAR.store(taskbar as isize, Relaxed);
            let mut hook = std::ptr::null_mut();
            if !taskbar.is_null() {
                let mut process = 0u32;
                let thread = GetWindowThreadProcessId(taskbar, &mut process);
                // Moves are also reported for the mouse over the taskbar, so only ask when needed.
                let last = if hides { EVENT_OBJECT_LOCATIONCHANGE } else { EVENT_OBJECT_REORDER };
                hook = SetWinEventHook(
                    EVENT_OBJECT_REORDER, last, std::ptr::null_mut(), Some(on_taskbar_changed), process, thread, WINEVENT_OUTOFCONTEXT,
                );
            }
            self.watched = (taskbar, hides, hook);
        }
    }

    fn paint(&mut self, bar: Bar) {
        let items: Vec<Item> = self.entries.iter().map(|e| Item { device: &e.device, shown: e.shown }).collect();
        let look = Look { settings: &self.settings, scale: self.scale(), height: bar.height.max(1) as usize, light: self.light, hover: self.hover };
        let c = render::strip(&items, &look);
        self.width = c.w;
        let edge = self.edge.unwrap_or_else(|| self.goal(bar)).round() as i32;
        let x = if bar.mirrored { edge } else { edge - c.w as i32 };
        show_canvas(self.hwnd, &c, x.min(bar.right - c.w as i32).max(bar.left), bar.top);
    }

    fn show_card(&self) {
        if !self.settings.names_on_hover {
            return;
        }
        let s = self.scale();
        let devices: Vec<&Device> = self.entries.iter().filter(|e| !e.leaving).map(|e| &e.device).collect();
        let c = render::card(&devices, &self.settings, s, self.light);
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
        if !self.hover {
            unsafe {
                let mut t = TRACKMOUSEEVENT { cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE, hwndTrack: self.hwnd, dwHoverTime: 0 };
                TrackMouseEvent(&mut t);
            }
            self.set_hover(true);
        }
    }
}

fn extra() -> panel::Extra {
    panel::Extra { starts_with_windows: install::starts_with_windows(), version: env!("CARGO_PKG_VERSION") }
}

/// Shows the settings window, and the batteries again if they were hidden.
fn open_settings() {
    let now = with_app(|a| {
        if a.settings.place == Place::Hidden {
            let mut s = a.settings.clone();
            s.move_to(s.before_hiding);
            a.apply(s);
        }
        (a.hwnd, a.settings.clone())
    });
    if let Some((hwnd, settings)) = now {
        let devices = LATEST.lock().unwrap().clone();
        panel::open(hwnd, WM_PANEL, &settings, &devices, extra());
    }
}

/// Keeps an open settings window in step with changes made outside it.
fn refresh_panel() {
    if panel::is_open() {
        if let Some(s) = with_app(|a| a.settings.clone()) {
            panel::settings_changed(&s, extra());
        }
    }
}

fn on_panel(what: WPARAM) {
    match what {
        panel::CHANGED => {
            if let Some(s) = panel::settings() {
                with_app(|a| a.apply(s));
            }
        }
        panel::STARTUP_TOGGLED => {
            install::set_start_with_windows(!install::starts_with_windows());
            refresh_panel(); // shows what Windows really has now
        }
        panel::REFRESH => drop(with_app(|a| a.worker.send(Order::Forget))),
        _ => {}
    }
}

/// Runs the right-click menu. Not inside `with_app`: messages keep arriving while it is open.
fn open_menu(hwnd: HWND) {
    let place = with_app(|a| {
        a.menu_open = true;
        unsafe { ShowWindow(a.card, SW_HIDE) };
        a.settings.place
    });
    let Some(place) = place else { return };
    let choice = unsafe {
        let menu = CreatePopupMenu();
        let add = |id, label: &str| AppendMenuW(menu, MF_STRING, id, wide(label).as_ptr());
        add(MENU_TASKBAR, "Show in the taskbar");
        add(MENU_TRAY, "Move into the ^");
        add(MENU_HIDE, "Hide (open Battery Bar to bring it back)");
        let current = [MENU_TASKBAR, MENU_TRAY, MENU_HIDE][place as usize] as u32;
        CheckMenuRadioItem(menu, MENU_TASKBAR as u32, MENU_HIDE as u32, current, MF_BYCOMMAND);
        AppendMenuW(menu, MF_SEPARATOR, 0, std::ptr::null());
        add(MENU_REFRESH, "Refresh now");
        add(MENU_SETTINGS, "Settings...");
        AppendMenuW(menu, MF_SEPARATOR, 0, std::ptr::null());
        add(MENU_QUIT, "Quit Battery Bar");
        let mut p = POINT { x: 0, y: 0 };
        GetCursorPos(&mut p);
        // Needed so the menu closes when the user clicks somewhere else.
        SetForegroundWindow(hwnd);
        let choice = TrackPopupMenu(menu, TPM_RETURNCMD | TPM_NONOTIFY | TPM_RIGHTBUTTON | TPM_BOTTOMALIGN, p.x, p.y, 0, hwnd, std::ptr::null());
        DestroyMenu(menu);
        PostMessageW(hwnd, WM_NULL, 0, 0);
        choice as usize
    };
    with_app(|a| {
        a.menu_open = false;
        a.hover = false;
        a.dirty = true;
        a.follow();
    });
    let move_to = |place| {
        with_app(|a| {
            let mut s = a.settings.clone();
            s.move_to(place);
            a.apply(s);
        });
        refresh_panel();
    };
    match choice {
        MENU_TASKBAR => move_to(Place::Taskbar),
        MENU_TRAY => move_to(Place::Tray),
        MENU_HIDE => move_to(Place::Hidden),
        MENU_REFRESH => drop(with_app(|a| a.worker.send(Order::Forget))),
        MENU_SETTINGS => open_settings(),
        MENU_QUIT => drop(unsafe { DestroyWindow(hwnd) }),
        _ => {}
    }
}

unsafe extern "system" fn on_message(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_DEVICES => {
            with_app(App::new_readings);
            if panel::is_open() {
                let devices = LATEST.lock().unwrap().clone();
                panel::devices_changed(&devices);
            }
        }
        WM_PANEL => on_panel(wp),
        WM_OPEN => open_settings(),
        WM_TRAY => match lp as u32 & 0xFFFF {
            WM_CONTEXTMENU => open_menu(hwnd),
            NIN_SELECT | NIN_KEYSELECT => open_settings(),
            _ => {}
        },
        WM_TIMER if wp == TIMER_NOTICE => drop(with_app(App::end_notice)),
        WM_FOREGROUND => drop(with_app(App::wake)),
        WM_TIMER if wp == TIMER_FOLLOW => drop(with_app(App::tick)),
        WM_TIMER if wp == TIMER_ANIMATE => drop(with_app(App::animate)),
        // Something was plugged in, removed, paired or turned on.
        WM_DEVICECHANGE => {
            with_app(|a| a.worker.send(Order::Read));
            return 1;
        }
        WM_POWERBROADCAST => {
            with_app(|a| a.worker.send(Order::Read));
            return 1;
        }
        WM_SETTINGCHANGE | WM_DPICHANGED | WM_DISPLAYCHANGE => {
            with_app(|a| {
                a.light = light_taskbar();
                a.animations = animations_on();
                a.dirty = true;
                a.wake();
                if a.settings.place == Place::Tray {
                    a.update();
                }
            });
        }
        WM_MOUSEMOVE => drop(with_app(App::mouse_moved)),
        WM_MOUSELEAVE => drop(with_app(|a| if !a.menu_open { a.set_hover(false) })),
        WM_RBUTTONUP => open_menu(hwnd),
        WM_MOUSEACTIVATE => return MA_NOACTIVATE as LRESULT,
        WM_DESTROY => {
            with_app(|a| a.tray = None); // Explorer needs the window to take the icons away
            PostQuitMessage(0);
        }
        _ if msg == TASKBAR_CREATED.load(Relaxed) => {
            with_app(|a| {
                if let Some(t) = &mut a.tray {
                    t.restore();
                }
                a.wake();
            });
        }
        _ => return DefWindowProcW(hwnd, msg, wp, lp),
    }
    0
}

/// Renders every state to PNG files, to check the design and for the README.
#[cfg(feature = "shots")]
fn shots(dir: &std::path::Path) {
    use devices::{Charge, Kind};
    use settings::{Show, GAPS, SIZES};
    let _ = std::fs::create_dir_all(dir);
    let automatic = Settings::default();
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
                    render::strip(&items, &Look { settings: &automatic, scale, height, light, hover: i == 0 && scale == 1.5 })
                })
                .collect();
            let w = rows.iter().map(|c| c.w).max().unwrap_or(1) + 16;
            let parts: Vec<_> = rows.iter().map(|c| { let p = (c, 8, y); y += height; p }).collect();
            let _ = render::save_on(&parts, w, height * rows.len(), back, &dir.join(format!("strip-{name}-{scale}x.png")));
        }
    }
    for (name, back, light) in [backs[1], backs[3]] {
        let sets: Vec<Canvas> = [&normal[..], &mixed[..], &[]].iter().map(|s| render::card(&s.iter().collect::<Vec<_>>(), &automatic, 2.0, light)).collect();
        let (w, h) = (sets.iter().map(|c| c.w).sum(), sets.iter().map(|c| c.h).max().unwrap_or(1));
        let mut x = 0;
        let parts: Vec<_> = sets.iter().map(|c| { let p = (c, x, 0); x += c.w; p }).collect();
        let _ = render::save_on(&parts, w, h, back, &dir.join(format!("card-{name}.png")));
    }
    // One row for each thing that can be chosen: what to show, size, gap, colour.
    let base = Settings::default;
    let mut choices: Vec<Settings> = [Show::Both, Show::Icon, Show::Number].map(|show| Settings { show, ..base() }).into();
    choices.extend(SIZES.map(|(size, _)| Settings { size, ..base() }));
    choices.extend(GAPS.map(|(gap, _)| Settings { gap, ..base() }));
    choices.extend([0x1A1A1A, 0x8CE99A, 0xFF8A80].map(|c| Settings { colour: Some(c), ..base() }));
    let items: Vec<Item> = mixed.iter().map(|device| Item { device, shown: 1.0 }).collect();
    for (name, back, light) in backs {
        let rows: Vec<Canvas> = choices.iter().map(|settings| render::strip(&items, &Look { settings, scale: 2.0, height: 72, light, hover: false })).collect();
        let w = rows.iter().map(|c| c.w).max().unwrap_or(1) + 16;
        let parts: Vec<_> = rows.iter().enumerate().map(|(i, c)| (c, 8, i * 72)).collect();
        let _ = render::save_on(&parts, w, 72 * rows.len(), back, &dir.join(format!("choices-{name}.png")));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hidden_taskbar_is_not_on_its_screen() {
        let screen = RECT { left: 0, top: 0, right: 1920, bottom: 1080 };
        let bar = |top| mostly_on(&RECT { left: 0, top, right: 1920, bottom: top + 48 }, &screen);
        assert!(bar(1032) && bar(1056) && bar(0) && bar(-24));
        assert!(!bar(1057) && !bar(1078) && !bar(-25) && !bar(-46));
    }

    #[test]
    fn paused_worker_reads_nothing_until_told() {
        let (send, orders) = channel();
        let worker = std::thread::spawn(move || work(std::ptr::null_mut(), orders));
        send.send(Order::Read).unwrap();
        send.send(Order::Run(false)).unwrap();
        drop(send);
        worker.join().unwrap();
        assert!(LATEST.lock().unwrap().is_empty());
    }
}

/// The same numbers every run, for tests with random input.
#[cfg(test)]
pub struct Dice(pub u64);

#[cfg(test)]
impl Dice {
    pub fn below(&mut self, n: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 16) as usize % n
    }

    pub fn yes(&mut self) -> bool {
        self.below(2) == 0
    }

    pub fn device(&mut self, i: usize) -> Device {
        use devices::{Charge, Kind};
        const NAMES: [&str; 8] = ["", "Mouse", "\u{1F3AE}\u{1F469}\u{200D}\u{1F680} pad \u{1F1F5}\u{1F1F9}", "\u{202E}\u{5E9}\u{5DC}\u{5D5}\u{5DD}", "a\u{301}\u{301}\u{301}\u{301}\u{301}", "\0\n\t&x", "WWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWW", "Xbox controller"];
        let kinds = [Kind::Mouse, Kind::Keyboard, Kind::Headset, Kind::Controller, Kind::Phone, Kind::Pen, Kind::Other];
        let name = if self.below(12) == 0 { "Long \u{1F3AE} name ".repeat(18) } else { NAMES[self.below(8)].into() };
        let charge = match self.below(3) { 0 => Charge::Unknown, 1 => Charge::Step(self.below(256) as u8), _ => Charge::Percent(self.below(256) as u8) };
        let asleep = if self.yes() { Instant::now().checked_sub(Duration::from_secs(self.below(9000) as u64)) } else { None };
        let source = ["bluetooth", "sony", "xbox", "corsair", "razer", ""][self.below(6)];
        Device { id: format!("{source}:{i}"), name, kind: kinds[self.below(7)], charge, charging: self.yes(), asleep }
    }

    pub fn settings(&mut self) -> Settings {
        use settings::*;
        Settings {
            place: [Place::Taskbar, Place::Tray, Place::Hidden][self.below(3)], show: [Show::Both, Show::Icon, Show::Number][self.below(3)],
            size: SIZES[self.below(3)].0, gap: GAPS[self.below(3)].0, colour: self.yes().then(|| self.0 as u32 & 0xFF_FFFF), low: self.below(6) as u8 * 5 + 5,
            ..Default::default()
        }
    }
}
