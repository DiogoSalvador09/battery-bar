//! Any Bluetooth device whose battery Windows itself knows: headphones, mice, keyboards,
//! pens, phones, controllers. Only reads properties Windows already has, sends nothing.

use super::{Charge, Device, Kind, Scan};
use windows_sys::core::{w, GUID, PCWSTR};
use windows_sys::Win32::Devices::DeviceAndDriverInstallation::*;
use windows_sys::Win32::Foundation::DEVPROPKEY;

const fn key(fmtid: u128, pid: u32) -> DEVPROPKEY {
    DEVPROPKEY { fmtid: GUID::from_u128(fmtid), pid }
}
const BATTERY: DEVPROPKEY = key(0x104EA319_6EE2_4701_BD47_8DDBF425BBE5, 2);
const CONNECTED: DEVPROPKEY = key(0x83DA6326_97A6_4088_9453_A1923F573B29, 15);
const CLASS: DEVPROPKEY = key(0x2BD67D8B_8BEB_48D5_87E0_6CDA3428040A, 10);
const NAME: DEVPROPKEY = key(0xA45C254E_DF1C_4EFD_8020_67D146A850E0, 14);
const CONTAINER: DEVPROPKEY = key(0x8C7ED206_3F8A_4827_B3AB_AE9E1FAEFC6C, 2);

/// Reads a property of at most N bytes: the bytes and how many there are.
fn property<const N: usize>(node: u32, k: &DEVPROPKEY) -> Option<([u8; N], usize)> {
    let mut buf = [0u8; N];
    let (mut kind, mut len) = (0u32, N as u32);
    let r = unsafe { CM_Get_DevNode_PropertyW(node, k, &mut kind, buf.as_mut_ptr(), &mut len, 0) };
    (r == CR_SUCCESS && len > 0).then_some((buf, len as usize))
}

/// Windows keeps the last battery level of devices that are off; those are not shown.
fn connected(node: u32) -> bool {
    property::<1>(node, &CONNECTED).is_some_and(|(v, _)| v[0] != 0)
}

fn battery(node: u32) -> Option<u8> {
    property::<1>(node, &BATTERY).map(|(v, _)| v[0]).filter(|b| *b <= 100)
}

fn container(node: u32) -> Option<[u8; 16]> {
    property(node, &CONTAINER).map(|(v, _)| v)
}

fn name(node: u32) -> String {
    let wide: Vec<u16> = property::<512>(node, &NAME)
        .map(|(b, len)| b[..len].chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).take_while(|c| *c != 0).collect())
        .unwrap_or_default();
    let name = String::from_utf16_lossy(&wide);
    if name.trim().is_empty() { "Bluetooth device".into() } else { name.trim().into() }
}

/// Adds every present device Windows lists under this bus: its node, and its id if it is a whole
/// device and not one of its parts.
fn nodes(bus: PCWSTR, out: &mut Vec<(u32, Option<String>)>) {
    let flags = CM_GETIDLIST_FILTER_ENUMERATOR | CM_GETIDLIST_FILTER_PRESENT;
    unsafe {
        let mut len = 0u32;
        if CM_Get_Device_ID_List_SizeW(&mut len, bus, flags) != CR_SUCCESS || len == 0 {
            return;
        }
        let mut buf = vec![0u16; len as usize + 64];
        if CM_Get_Device_ID_ListW(bus, buf.as_mut_ptr(), buf.len() as u32, flags) != CR_SUCCESS {
            return;
        }
        for id in buf.split_inclusive(|c| *c == 0).take_while(|s| s.len() > 1) {
            let mut node = 0u32;
            if CM_Locate_DevNodeW(&mut node, id.as_ptr(), CM_LOCATE_DEVNODE_NORMAL) == CR_SUCCESS {
                let id = String::from_utf16_lossy(&id[..id.len() - 1]).to_ascii_uppercase();
                let whole = id.starts_with("BTHENUM\\DEV_") || id.starts_with("BTHLE\\DEV_");
                out.push((node, whole.then_some(id)));
            }
        }
    }
}

/// What it is: from the product words in its name, then the class it announces, then its brand.
pub fn kind_of(name: &str, class: Option<u32>) -> Kind {
    let n = name.to_lowercase();
    let has = |words: &[&str]| words.iter().any(|w| n.contains(w));
    // Short words also sit inside people's names (Spencer, Honorato), so those must stand alone.
    let word = |words: &[&str]| n.split(|c: char| !c.is_alphanumeric()).any(|w| words.contains(&w));
    if has(&["buds", "headphone", "headset", "airpods", "wh-", "wf-", "soundcore"]) {
        return Kind::Headset;
    }
    if has(&["controller", "gamepad", "joy-con", "dualsense", "dualshock"]) {
        return Kind::Controller;
    }
    if has(&["keyboard", "teclado", "mx keys"]) {
        return Kind::Keyboard;
    }
    let keychron_mouse = n.split("keychron m").nth(1).is_some_and(|r| r.starts_with(|c: char| c.is_ascii_digit()));
    if has(&["mouse", "mx master", "mx anywhere", "trackpad", "trackball"]) || word(&["rato"]) || keychron_mouse {
        return Kind::Mouse;
    }
    match class.map(|c| ((c >> 8) & 0x1F, (c >> 2) & 0x3F)) {
        Some((2, _)) => Kind::Phone,
        Some((4, _)) => Kind::Headset,
        Some((5, minor)) if minor & 15 == 7 => Kind::Pen,
        Some((5, minor)) if minor & 0x20 != 0 => Kind::Mouse,
        Some((5, minor)) if minor & 0x10 != 0 => Kind::Keyboard,
        Some((5, minor)) if matches!(minor & 15, 1 | 2) => Kind::Controller,
        _ if word(&["pen", "stylus"]) => Kind::Pen,
        _ if has(&["keychron"]) => Kind::Keyboard,
        _ if has(&["8bitdo"]) => Kind::Controller,
        _ => Kind::Other,
    }
}

/// A connected device.
struct Known {
    id: String,
    node: u32,
    name: String,
    kind: Kind,
    /// Every node of this device. The battery can sit on any of them, and can appear late.
    parts: Vec<u32>,
}

/// The devices as last listed, so that most looks only read what can change.
#[derive(Default)]
pub struct Bluetooth {
    known: Vec<Known>,
    /// Paired but not connected.
    off: Vec<u32>,
    listed: bool,
}

impl Bluetooth {
    /// List everything again on the next `scan`.
    pub fn rescan(&mut self) {
        self.listed = false;
    }

    fn list(&mut self) {
        self.known.clear();
        self.off.clear();
        self.listed = true;
        let mut all = Vec::new();
        for bus in [w!("BTHENUM"), w!("BTHLE"), w!("BTHLEDEVICE")] {
            nodes(bus, &mut all);
        }
        // The container id ties the parts of a device together.
        let mut containers: Option<Vec<_>> = None;
        for i in 0..all.len() {
            let node = all[i].0;
            let Some(id) = all[i].1.take() else { continue };
            if !connected(node) {
                self.off.push(node);
                continue;
            }
            let containers = containers.get_or_insert_with(|| all.iter().map(|(n, _)| container(*n)).collect());
            let own = containers[i];
            let parts = all.iter().zip(containers.iter()).filter(|(_, c)| own.is_some() && **c == own).map(|((n, _), _)| *n).collect();
            let name = name(node);
            let class = property::<4>(node, &CLASS).filter(|(_, len)| *len == 4).map(|(v, _)| u32::from_le_bytes(v));
            self.known.push(Known { id: format!("bluetooth:{id}"), node, kind: kind_of(&name, class), name, parts });
        }
    }

    pub fn scan(&mut self, out: &mut Scan) {
        if !self.listed || self.known.iter().any(|k| !connected(k.node)) || self.off.iter().any(|n| connected(*n)) {
            self.list();
        }
        for k in &self.known {
            let Some(percent) = k.parts.iter().find_map(|n| battery(*n)) else { continue };
            out.found.push(Device {
                id: k.id.clone(), name: k.name.clone(), kind: k.kind,
                charge: Charge::Percent(percent), charging: false, asleep: None,
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kinds() {
        assert_eq!(kind_of("Xbox Wireless Controller", None), Kind::Controller);
        assert_eq!(kind_of("Surface Pen", None), Kind::Pen);
        assert_eq!(kind_of("L1", Some(0x240404)), Kind::Headset);
        assert_eq!(kind_of("BT5.0", Some(0x002580)), Kind::Mouse);
        assert_eq!(kind_of("Foo", Some(0x002540)), Kind::Keyboard);
        assert_eq!(kind_of("My phone", Some(0x5A020C)), Kind::Phone);
        assert_eq!(kind_of("Thing", None), Kind::Other);
    }

    #[test]
    fn owners_are_not_pens_or_mice() {
        assert_eq!(kind_of("Spencer's AirPods Pro", Some(0x240418)), Kind::Headset);
        assert_eq!(kind_of("Honorato's AirPods", None), Kind::Headset);
        assert_eq!(kind_of("Penny's iPhone", Some(0x5A020C)), Kind::Phone);
        assert_eq!(kind_of("OpenRun by Aspen", None), Kind::Other);
        assert_eq!(kind_of("Rato sem fios", None), Kind::Mouse);
    }

    #[test]
    fn product_before_brand() {
        assert_eq!(kind_of("Keychron M6", None), Kind::Mouse);
        assert_eq!(kind_of("Keychron K2 Max", None), Kind::Keyboard);
        assert_eq!(kind_of("8BitDo Retro Keyboard", None), Kind::Keyboard);
        assert_eq!(kind_of("8BitDo Retro R8 Mouse", None), Kind::Mouse);
        assert_eq!(kind_of("8BitDo Ultimate", None), Kind::Controller);
    }
}
