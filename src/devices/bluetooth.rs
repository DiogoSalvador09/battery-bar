//! Any Bluetooth device whose battery Windows itself knows: headphones, mice, keyboards,
//! pens, phones, controllers. Only reads properties Windows already has, sends nothing.

use super::{Charge, Device, Kind, Scan};
use windows_sys::core::GUID;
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

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn property(node: u32, k: &DEVPROPKEY) -> Option<Vec<u8>> {
    let mut buf = [0u8; 512];
    let (mut kind, mut len) = (0u32, buf.len() as u32);
    let r = unsafe { CM_Get_DevNode_PropertyW(node, k, &mut kind, buf.as_mut_ptr(), &mut len, 0) };
    (r == CR_SUCCESS && len > 0).then(|| buf[..len as usize].to_vec())
}

/// Every present device Windows lists under this bus ("BTHENUM", "BTHLE").
fn nodes(bus: &str) -> Vec<(String, u32)> {
    let filter = wide(bus);
    let flags = CM_GETIDLIST_FILTER_ENUMERATOR | CM_GETIDLIST_FILTER_PRESENT;
    let mut out = Vec::new();
    unsafe {
        let mut len = 0u32;
        if CM_Get_Device_ID_List_SizeW(&mut len, filter.as_ptr(), flags) != CR_SUCCESS || len == 0 {
            return out;
        }
        let mut buf = vec![0u16; len as usize + 64];
        if CM_Get_Device_ID_ListW(filter.as_ptr(), buf.as_mut_ptr(), buf.len() as u32, flags) != CR_SUCCESS {
            return out;
        }
        for id in buf.split(|c| *c == 0).take_while(|s| !s.is_empty()) {
            let id = String::from_utf16_lossy(id);
            let mut node = 0u32;
            if CM_Locate_DevNodeW(&mut node, wide(&id).as_ptr(), CM_LOCATE_DEVNODE_NORMAL) == CR_SUCCESS {
                out.push((id.to_ascii_uppercase(), node));
            }
        }
    }
    out
}

/// What it is, from its name first and then from the class it announces.
pub fn kind_of(name: &str, class: Option<u32>) -> Kind {
    let n = name.to_lowercase();
    let has = |words: &[&str]| words.iter().any(|w| n.contains(w));
    if has(&["controller", "gamepad", "joy-con", "dualsense", "dualshock", "8bitdo"]) {
        return Kind::Controller;
    }
    if has(&["keyboard", "keychron", "teclado", "mx keys"]) {
        return Kind::Keyboard;
    }
    if has(&["mouse", "mx master", "mx anywhere", "trackpad", "trackball", "rato"]) {
        return Kind::Mouse;
    }
    if has(&["pen", "stylus"]) && !has(&["open"]) {
        return Kind::Pen;
    }
    if has(&["buds", "headphone", "headset", "airpods", "earbuds", "wh-", "wf-", "soundcore"]) {
        return Kind::Headset;
    }
    match class.map(|c| ((c >> 8) & 0x1F, (c >> 2) & 0x3F)) {
        Some((2, _)) => Kind::Phone,
        Some((4, _)) => Kind::Headset,
        Some((5, minor)) if minor & 0x20 != 0 => Kind::Mouse,
        Some((5, minor)) if minor & 0x10 != 0 => Kind::Keyboard,
        Some((5, minor)) if matches!(minor & 15, 1 | 2) => Kind::Controller,
        _ => Kind::Other,
    }
}

pub fn scan(out: &mut Scan) {
    let all: Vec<(String, u32)> = ["BTHENUM", "BTHLE", "BTHLEDEVICE"].iter().flat_map(|b| nodes(b)).collect();
    // The battery can sit on any part of a device; the container id ties the parts together.
    let batteries: Vec<(Vec<u8>, u8)> = all
        .iter()
        .filter_map(|(_, n)| Some((property(*n, &CONTAINER)?, *property(*n, &BATTERY)?.first()?)))
        .filter(|(_, b)| *b <= 100)
        .collect();
    for (id, node) in all.iter().filter(|(id, _)| id.starts_with("BTHENUM\\DEV_") || id.starts_with("BTHLE\\DEV_")) {
        // Windows keeps the last battery level of devices that are off; those are not shown.
        if property(*node, &CONNECTED).is_none_or(|v| v[0] == 0) {
            continue;
        }
        let Some(container) = property(*node, &CONTAINER) else { continue };
        let Some(&(_, percent)) = batteries.iter().find(|(c, _)| *c == container) else { continue };
        let name = property(*node, &NAME)
            .map(|b| b.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).take_while(|c| *c != 0).collect::<Vec<_>>())
            .map(|w| String::from_utf16_lossy(&w).trim().to_string())
            .filter(|n| !n.is_empty())
            .unwrap_or_else(|| "Bluetooth device".into());
        let class = property(*node, &CLASS).filter(|v| v.len() >= 4).map(|v| u32::from_le_bytes([v[0], v[1], v[2], v[3]]));
        out.found.push(Device {
            id: format!("bluetooth:{id}"), kind: kind_of(&name, class), name,
            charge: Charge::Percent(percent), charging: false, asleep: None,
        });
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
}
