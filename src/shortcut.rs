//! The Start menu entry. windows-sys has no COM classes, so the two interfaces are called by
//! their place in the method table.

use crate::tray::import;
use std::ffi::{c_void, OsStr};
use std::mem::transmute;
use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use windows_sys::core::{GUID, HRESULT, PCWSTR};
use windows_sys::Win32::System::Com::*;
use windows_sys::Win32::UI::Shell::ShellLink;

const SHELL_LINK_W: GUID = GUID::from_u128(0x000214F9_0000_0000_C000_000000000046);
const PERSIST_FILE: GUID = GUID::from_u128(0x0000010B_0000_0000_C000_000000000046);

// IUnknown, then IShellLinkW, then IPersistFile.
const QUERY_INTERFACE: usize = 0;
const RELEASE: usize = 2;
const SET_DESCRIPTION: usize = 7;
const SET_WORKING_DIRECTORY: usize = 9;
const SET_PATH: usize = 20;
const SAVE: usize = 6;

type Initialize = unsafe extern "system" fn(*const c_void, u32) -> HRESULT;
type Uninitialize = unsafe extern "system" fn();
type CreateInstance = unsafe extern "system" fn(*const GUID, *mut c_void, CLSCTX, *const GUID, *mut *mut c_void) -> HRESULT;

/// Lists the program in the Start menu, replacing an older entry.
pub fn create(target: &Path) {
    if let Some(dir) = programs() {
        create_in(&dir, target);
    }
}

pub fn remove() {
    if let Some(dir) = programs() {
        let _ = std::fs::remove_file(link(&dir));
    }
}

fn programs() -> Option<PathBuf> {
    std::env::var_os("APPDATA").map(|d| Path::new(&d).join(r"Microsoft\Windows\Start Menu\Programs"))
}

fn link(dir: &Path) -> PathBuf {
    dir.join("Battery Bar.lnk")
}

fn create_in(dir: &Path, target: &Path) -> bool {
    // Looked up here and not imported, so ole32 is not loaded on every normal start.
    let find = |name| import("ole32.dll", name);
    let (Some(init), Some(uninit), Some(make)) = (find(c"CoInitializeEx"), find(c"CoUninitialize"), find(c"CoCreateInstance")) else {
        return false;
    };
    unsafe {
        let (init, uninit, make): (Initialize, Uninitialize, CreateInstance) = (transmute(init), transmute(uninit), transmute(make));
        // Fails when this thread already uses COM in another mode, which is fine for us.
        let ours = init(std::ptr::null(), (COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE) as u32) >= 0;
        let mut shell_link = std::ptr::null_mut();
        let made = make(&ShellLink, std::ptr::null_mut(), CLSCTX_INPROC_SERVER, &SHELL_LINK_W, &mut shell_link) >= 0;
        let saved = made && !shell_link.is_null() && write(shell_link, &link(dir), target);
        if ours {
            uninit();
        }
        saved
    }
}

/// Fills in the link, saves it and lets go of it.
unsafe fn write(shell_link: *mut c_void, file: &Path, target: &Path) -> bool {
    let mut ok = set(shell_link, SET_PATH, target.as_os_str());
    set(shell_link, SET_DESCRIPTION, OsStr::new("Battery levels of your wireless devices in the taskbar"));
    if let Some(dir) = target.parent() {
        set(shell_link, SET_WORKING_DIRECTORY, dir.as_os_str());
    }
    let query: unsafe extern "system" fn(*mut c_void, *const GUID, *mut *mut c_void) -> HRESULT = transmute(method(shell_link, QUERY_INTERFACE));
    let mut persist = std::ptr::null_mut();
    if query(shell_link, &PERSIST_FILE, &mut persist) >= 0 && !persist.is_null() {
        let save: unsafe extern "system" fn(*mut c_void, PCWSTR, i32) -> HRESULT = transmute(method(persist, SAVE));
        ok = ok && save(persist, wide(file.as_os_str()).as_ptr(), 1) >= 0;
        release(persist);
    } else {
        ok = false;
    }
    release(shell_link);
    ok
}

/// The function at `index` in the object's method table.
unsafe fn method(object: *mut c_void, index: usize) -> *const c_void {
    *(*(object as *const *const *const c_void)).add(index)
}

/// Every setter used here takes one piece of text.
unsafe fn set(object: *mut c_void, index: usize, value: &OsStr) -> bool {
    let f: unsafe extern "system" fn(*mut c_void, PCWSTR) -> HRESULT = transmute(method(object, index));
    f(object, wide(value).as_ptr()) >= 0
}

unsafe fn release(object: *mut c_void) {
    let f: unsafe extern "system" fn(*mut c_void) -> u32 = transmute(method(object, RELEASE));
    f(object);
}

/// Keeps odd characters in user names, which a round trip through `str` could lose.
fn wide(s: &OsStr) -> Vec<u16> {
    s.encode_wide().chain(std::iter::once(0)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Read back by Windows Script Host, which itself only opens names in the system code page.
    #[test]
    fn round_trip() {
        let dir = std::env::temp_dir().join(format!("battery-bar-test-{} ção", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let target = dir.join("battery-bar.exe");
        std::fs::write(&target, "").unwrap();
        assert!(create_in(&dir, &target));
        assert!(create_in(&dir, &target), "replaces an existing entry");
        assert!(!create_in(&dir.join("missing"), &target));
        let script = "[Console]::OutputEncoding = [Text.Encoding]::UTF8; $l = (New-Object -ComObject WScript.Shell).CreateShortcut($env:LNK); $l.TargetPath; $l.WorkingDirectory; $l.Description";
        let out = std::process::Command::new("powershell").args(["-NoProfile", "-Command", script]).env("LNK", link(&dir)).output().unwrap();
        let text = String::from_utf8_lossy(&out.stdout).into_owned();
        let lines: Vec<&str> = text.trim_start_matches('\u{feff}').lines().collect();
        // Windows writes short folder names like RUNNER~1 out in full, so compare where they lead.
        let real = |p: &str| std::fs::canonicalize(p).ok();
        let same = lines.len() == 3 && real(lines[0]) == real(target.to_str().unwrap()) && real(lines[1]) == real(dir.to_str().unwrap());
        let _ = std::fs::remove_dir_all(&dir);
        assert!(same && lines[2] == "Battery levels of your wireless devices in the taskbar", "{lines:?}");
    }
}
