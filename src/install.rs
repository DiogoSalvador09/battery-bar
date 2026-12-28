//! Copies the program into the user's own folder on first run, starts it with Windows and
//! lists it in Settings > Apps so it can be removed there. No administrator rights.

use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::System::Registry::*;
use windows_sys::Win32::System::Threading::*;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

const EXE: &str = "battery-bar.exe";
const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
/// Where Task Manager and Settings note that the user turned a startup app off.
const APPROVED_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run";
const APP_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Uninstall\BatteryBar";
const NAME: &str = "BatteryBar";
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

pub fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn local() -> PathBuf {
    std::env::var_os("LOCALAPPDATA").map(PathBuf::from).unwrap_or_else(std::env::temp_dir)
}

fn program_dir() -> PathBuf {
    local().join("Programs").join(NAME)
}

/// Settings live here.
pub fn data_dir() -> PathBuf {
    let d = local().join("battery-bar");
    let _ = std::fs::create_dir_all(&d);
    d
}

fn set_text(key: &str, name: &str, value: &str) {
    let (key, name, value) = (wide(key), wide(name), wide(value));
    unsafe {
        RegSetKeyValueW(HKEY_CURRENT_USER, key.as_ptr(), name.as_ptr(), REG_SZ, value.as_ptr() as *const _, (value.len() * 2) as u32);
    }
}

pub fn read_number(key: &str, name: &str) -> Option<u32> {
    let (key, name) = (wide(key), wide(name));
    let (mut v, mut len) = (0u32, 4u32);
    let r = unsafe {
        RegGetValueW(HKEY_CURRENT_USER, key.as_ptr(), name.as_ptr(), RRF_RT_REG_DWORD, std::ptr::null_mut(), &mut v as *mut u32 as *mut _, &mut len)
    };
    (r == 0).then_some(v)
}

pub fn starts_with_windows() -> bool {
    let (key, approved, name) = (wide(RUN_KEY), wide(APPROVED_KEY), wide(NAME));
    unsafe {
        let listed = RegGetValueW(HKEY_CURRENT_USER, key.as_ptr(), name.as_ptr(), RRF_RT_REG_SZ, std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null_mut()) == 0;
        let (mut state, mut len) = ([0u8; 32], 32u32);
        let noted = RegGetValueW(
            HKEY_CURRENT_USER, approved.as_ptr(), name.as_ptr(), RRF_RT_REG_BINARY, std::ptr::null_mut(), state.as_mut_ptr() as *mut _, &mut len,
        ) == 0;
        // An odd first byte means turned off.
        listed && !(noted && state[0] & 1 == 1)
    }
}

pub fn set_start_with_windows(on: bool) {
    let (approved, name) = (wide(APPROVED_KEY), wide(NAME));
    unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, approved.as_ptr(), name.as_ptr()) };
    if on {
        if let Ok(exe) = std::env::current_exe() {
            set_text(RUN_KEY, NAME, &format!("\"{}\"", exe.display()));
        }
    } else {
        let (key, name) = (wide(RUN_KEY), wide(NAME));
        unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, key.as_ptr(), name.as_ptr()) };
    }
}

/// Asks a running copy to close and waits for it.
fn close_running() {
    unsafe {
        let hwnd = FindWindowW(wide(crate::CLASS).as_ptr(), std::ptr::null());
        if hwnd.is_null() {
            return;
        }
        let mut pid = 0u32;
        GetWindowThreadProcessId(hwnd, &mut pid);
        let process = OpenProcess(PROCESS_SYNCHRONIZE, 0, pid);
        PostMessageW(hwnd, WM_CLOSE, 0, 0);
        if !process.is_null() {
            WaitForSingleObject(process, 5000);
            CloseHandle(process);
        }
    }
}

fn is_dev_build(exe: &Path) -> bool {
    exe.components().any(|c| c.as_os_str().eq_ignore_ascii_case("target"))
}

/// Started from Downloads or anywhere else: install, start the installed copy, return true.
pub fn install_and_start() -> bool {
    let Ok(exe) = std::env::current_exe() else { return false };
    let dir = program_dir();
    let target = dir.join(EXE);
    if is_dev_build(&exe) || exe.to_string_lossy().eq_ignore_ascii_case(&target.to_string_lossy()) {
        return false;
    }
    // Opened twice in a row: the first one is already doing this.
    unsafe {
        CreateMutexW(std::ptr::null(), 0, wide("Local\\battery-bar-install").as_ptr());
        if GetLastError() == ERROR_ALREADY_EXISTS {
            return true;
        }
    }
    let first = !target.exists();
    close_running();
    if std::fs::create_dir_all(&dir).is_err() || std::fs::copy(&exe, &target).is_err() {
        return false; // run from where it is
    }
    // Copying also copies the "downloaded from the internet" mark, which the user already accepted.
    let _ = std::fs::remove_file(format!("{}:Zone.Identifier", target.display()));
    let path = target.display().to_string();
    set_text(APP_KEY, "DisplayName", "Battery Bar");
    set_text(APP_KEY, "DisplayVersion", env!("CARGO_PKG_VERSION"));
    set_text(APP_KEY, "Publisher", "Diogo Salvador");
    set_text(APP_KEY, "DisplayIcon", &path);
    set_text(APP_KEY, "UninstallString", &format!("\"{path}\" --uninstall"));
    if first {
        set_text(RUN_KEY, NAME, &format!("\"{path}\""));
    }
    std::process::Command::new(&target).current_dir(&dir).spawn().is_ok()
}

pub fn uninstall() {
    close_running();
    set_start_with_windows(false);
    let _ = std::fs::remove_dir_all(data_dir());
    unsafe { RegDeleteTreeW(HKEY_CURRENT_USER, wide(APP_KEY).as_ptr()) };
    let dir = program_dir();
    if dir.join(EXE).exists() {
        // A program cannot delete itself, so a hidden prompt does it a moment later.
        let _ = std::process::Command::new("cmd")
            .raw_arg(format!("/C ping -n 3 127.0.0.1 >nul & rmdir /S /Q \"{}\"", dir.display()))
            .current_dir(std::env::temp_dir())
            .creation_flags(CREATE_NO_WINDOW)
            .spawn();
    }
}
