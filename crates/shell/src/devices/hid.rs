//! Only send battery queries to explicitly supported receivers.
mod barracuda_x;

use super::Gadget;
use barracuda_x::Bridge;
use std::fs::{File, OpenOptions};
use kit::receivers::Model;
use std::io::Write;
use std::os::fd::AsRawFd;
use std::os::unix::fs::OpenOptionsExt;
use std::time::Duration;

#[repr(C)]
#[derive(Default)]
struct RawInfo {
    bus: u32,
    vendor: u16,
    product: u16,
}

pub(super) fn scan() -> Vec<Gadget> {
    let mut out = Vec::new();
    for receiver in kit::device_support::connected().into_iter().filter(|r| r.enabled() && r.accessible) {
        let (vendor, product) = receiver.model.usb();
        let path = receiver.node;
        let Ok(mut file) = OpenOptions::new().read(true).write(true).custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK).open(&path) else { continue };
        // A hotplug can reuse the node between enumeration and open.
        let mut raw = RawInfo::default();
        // SAFETY: HIDIOCGRAWINFO writes an 8-byte hidraw_devinfo to aligned storage on a live fd.
        if unsafe { libc::ioctl(file.as_raw_fd(), libc::_IOR::<RawInfo>(b'H' as u32, 3), &raw mut raw) } < 0
            || raw.bus != 3 || raw.vendor != vendor || raw.product != product
        {
            continue;
        }
        let reading = match receiver.model {
            Model::BarracudaChroma => barracuda(&mut file),
            Model::BarracudaXMacronix => barracuda_x::read(&mut file, Bridge::Macronix),
            Model::BarracudaXYsTech => barracuda_x::read(&mut file, Bridge::YsTech),
        };
        let Some((level, charging)) = reading else { continue };
        out.push(Gadget {
            path: path.display().to_string(), id: receiver.id,
            name: receiver.model.name().into(), glyph: "headset_mic", level, charging, coarse: None, own: false,
        });
    }
    out
}

fn barracuda(file: &mut File) -> Option<(u8, bool)> {
    if query(file, 0x20)? != 1 {
        return None;
    }
    let level = query(file, 0x21).filter(|v| *v <= 100)?;
    Some((level, query(file, 0x2a) == Some(1)))
}

fn query(file: &mut File, property: u8) -> Option<u8> {
    let mut report = [0u8; 64];
    report[0] = 2;
    report[2] = 0x60;
    report[6] = 4;
    report[9] = 0x80;
    report[10] = property;
    report[62] = report[..62].iter().fold(0, |a, b| a ^ b);
    for _ in 0..3 {
        if file.write(&report).ok()? != report.len() {
            return None;
        }
        std::thread::sleep(Duration::from_millis(100));
        let mut reply = [0u8; 64];
        reply[0] = 2;
        // SAFETY: HIDIOCGFEATURE encodes the exact writable report size and file stays open.
        let n = unsafe { libc::ioctl(file.as_raw_fd(), libc::_IOWR::<[u8; 64]>(b'H' as u32, 7), reply.as_mut_ptr()) };
        if n >= 14 && reply[0] == 2 && reply[2] == 0x60 && reply[10] == property {
            return Some(reply[13]);
        }
    }
    None
}

#[test]
#[ignore = "requires a connected Barracuda X Chroma receiver"]
fn live_barracuda() {
    let devices = scan();
    let g = devices.iter().find(|g| g.name == "Razer Barracuda X Chroma").unwrap();
    println!("{} {}% charging={}", g.name, g.level, g.charging);
}
