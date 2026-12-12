mod hid;
mod prompt;

use crate::app::{App, Peek};
use gtk::glib;
use std::collections::HashMap;
use std::rc::Rc;
use std::time::Duration;
use zbus::zvariant::OwnedObjectPath;

const UPOWER: &str = "org.freedesktop.UPower";
const DEVICE: &str = "org.freedesktop.UPower.Device";

#[derive(Clone, Debug, PartialEq)]
pub struct Gadget {
    pub path: String,
    /// Stays the same for one device across connections (its serial or address), for its
    /// battery history.
    pub id: String,
    pub name: String,
    pub glyph: &'static str,
    pub level: u8,
    pub coarse: Option<&'static str>,
    pub charging: bool,
    pub own: bool,
}

fn glyph(kind: u32) -> &'static str {
    match kind {
        2 => "battery_full",
        3 | 4 => "battery_charging_full",
        5 => "mouse",
        6 => "keyboard",
        7 | 8 => "smartphone",
        9 => "music_note",
        10 => "tablet",
        11 => "computer",
        12 => "sports_esports",
        13 => "edit",
        14 => "touch_app",
        17 => "headset_mic",
        18 | 21 => "speaker",
        19 => "headphones",
        20 => "videocam",
        22 => "settings_remote",
        23 => "print",
        24 => "scanner",
        25 => "photo_camera",
        26 => "watch",
        27 => "toys",
        _ => "bluetooth",
    }
}

fn kind_name(kind: u32) -> &'static str {
    match kind {
        5 => "Mouse",
        6 => "Keyboard",
        8 => "Phone",
        10 => "Tablet",
        12 => "Controller",
        13 => "Pen",
        14 => "Touchpad",
        17 => "Headset",
        18 => "Speaker",
        19 => "Headphones",
        26 => "Watch",
        _ => "Device",
    }
}

fn coarse(level: u32) -> Option<(u8, &'static str)> {
    match level {
        3 => Some((20, "Low")),
        4 => Some((5, "Critical")),
        6 => Some((55, "Normal")),
        7 => Some((80, "High")),
        8 => Some((100, "Full")),
        _ => None,
    }
}

fn tidy(model: &str) -> String {
    let m = model.trim();
    let m = m.strip_prefix("Logitech ").filter(|_| m.len() > 14).unwrap_or(m);
    m.chars().filter(|c| !c.is_control()).take(28).collect()
}

/// A device's properties, all in one call (one call each would be eight per device on every
/// change UPower signals), without a proxy that would watch them on the bus too.
async fn properties(conn: &zbus::Connection, path: &str) -> Option<HashMap<String, zbus::zvariant::OwnedValue>> {
    let props = zbus::fdo::PropertiesProxy::builder(conn).destination(UPOWER).ok()?.path(path.to_string()).ok()?.cache_properties(zbus::proxy::CacheProperties::No).build().await.ok()?;
    props.get_all(zbus::names::InterfaceName::from_static_str_unchecked(DEVICE)).await.ok()
}

async fn read(conn: &zbus::Connection, path: &str) -> Option<Gadget> {
    let map = properties(conn, path).await?;
    let get = |k: &str| map.get(k);
    let kind: u32 = get("Type")?.downcast_ref().ok()?;
    let supply: bool = get("PowerSupply").and_then(|v| v.downcast_ref().ok()).unwrap_or(false);
    let present: bool = get("IsPresent").and_then(|v| v.downcast_ref().ok()).unwrap_or(true);
    if kind == 1 || !present {
        return None;
    }
    let own = supply && kind == 2;
    if supply && !own {
        return None;
    }
    let percent: f64 = get("Percentage").and_then(|v| v.downcast_ref().ok()).unwrap_or(0.0);
    let level: u32 = get("BatteryLevel").and_then(|v| v.downcast_ref().ok()).unwrap_or(0);
    let state: u32 = get("State").and_then(|v| v.downcast_ref().ok()).unwrap_or(0);
    let model: String = get("Model").and_then(|v| v.downcast_ref().ok()).unwrap_or_default();
    let serial: String = get("Serial").and_then(|v| v.downcast_ref().ok()).unwrap_or_default();
    let (value, label) = match coarse(level) {
        Some((v, l)) => (v, Some(l)),
        None => {
            if percent <= 0.0 && state == 0 {
                return None;
            }
            (percent.round().clamp(0.0, 100.0) as u8, None)
        }
    };
    let name = if own {
        "This Computer".to_string()
    } else if model.trim().is_empty() {
        kind_name(kind).to_string()
    } else {
        tidy(&model)
    };
    // UPower names a device without a serial by the order it came in, which another can take
    // later: its model keeps the two apart.
    let id = match serial.trim() {
        "" => format!("{}:{}", path.rsplit('/').next().unwrap_or(path), model.trim()),
        s => format!("upower:{}", s.to_lowercase()),
    };
    Some(Gadget { path: path.to_string(), id, name, glyph: if own { "laptop" } else { glyph(kind) }, level: value, coarse: label, charging: state == 1, own })
}

async fn scan(conn: &zbus::Connection) -> Vec<Gadget> {
    let Ok(proxy) = zbus::Proxy::new_owned(conn.clone(), UPOWER, "/org/freedesktop/UPower", UPOWER).await else { return Vec::new() };
    let Ok(paths) = proxy.call::<_, _, Vec<OwnedObjectPath>>("EnumerateDevices", &()).await else { return Vec::new() };
    let mut out = Vec::new();
    for p in paths.iter().take(24) {
        if let Some(g) = read(conn, p.as_str()).await {
            out.push(g);
        }
    }
    out
}

#[derive(Clone, Copy)]
enum Source {
    UPower,
    BlueZ,
    Hid,
}

#[derive(Default)]
struct Batteries {
    upower: Vec<Gadget>,
    bluez: Vec<Gadget>,
    hid: Vec<Gadget>,
}

impl Batteries {
    fn update(&mut self, source: Source, list: Vec<Gadget>) -> Vec<Gadget> {
        match source {
            Source::UPower => self.upower = list,
            Source::BlueZ => self.bluez = list,
            Source::Hid => self.hid = list,
        }
        let mut out = self.upower.clone();
        // Match across providers only. Two receivers of the same model can coexist.
        for extra in [&self.bluez, &self.hid] {
            let mut matched = vec![false; out.len()];
            for g in extra {
                let duplicate = out.iter().zip(&mut matched).find(|(old, used)| {
                    !**used && !old.own && (old.id == g.id || old.name.eq_ignore_ascii_case(&g.name))
                });
                if let Some((_, used)) = duplicate {
                    *used = true;
                } else {
                    out.push(g.clone());
                }
            }
        }
        out.sort_by(|a, b| b.own.cmp(&a.own).then_with(|| a.name.cmp(&b.name)).then_with(|| a.id.cmp(&b.id)));
        out
    }
}

async fn bluetooth(conn: &zbus::Connection) -> Vec<Gadget> {
    kit::bluez::read(conn).await.devices.into_iter().filter(|d| d.connected).filter_map(|d| {
        let level = d.battery.filter(|v| *v <= 100)?;
        // Use the same history key as UPower when it reports the Bluetooth address.
        let id = if d.address.is_empty() { d.path.clone() } else { format!("upower:{}", d.address.to_lowercase()) };
        Some(Gadget { path: d.path, id, name: tidy(&d.name), glyph: kit::bluez::symbol(&d.icon), level, charging: false, coarse: None, own: false })
    }).collect()
}

pub fn start(app: &Rc<App>) -> async_channel::Sender<()> {
    let weak = Rc::downgrade(app);
    let (tx, rx) = async_channel::unbounded();
    glib::spawn_future_local(async move {
        let mut sources = Batteries::default();
        let mut warned: HashMap<String, u8> = HashMap::new();
        while let Ok((source, devices)) = rx.recv().await {
            let Some(app) = weak.upgrade() else { break };
            let list = sources.update(source, devices);
            if *app.gadgets.borrow() == list {
                continue;
            }
            for g in list.iter().filter(|g| !g.own) {
                let mark = warned.entry(g.path.clone()).or_insert(101);
                if g.charging || g.level > 20 {
                    *mark = 101;
                } else if let Some(t) = [5u8, 10, 20].into_iter().find(|t| g.level <= *t && *mark > *t) {
                    let first = *mark == 101 && !app.gadgets.borrow().iter().any(|o| o.path == g.path);
                    *mark = t;
                    if !first || g.level <= 10 {
                        app.request(Peek::Battery { level: g.level, device: Some((g.name.clone(), g.glyph)) });
                    }
                }
            }
            app.set_gadgets(list);
        }
    });

    let usb = tx.clone();
    let (wake, refresh) = async_channel::bounded(1);
    prompt::start(app, wake.clone());
    glib::spawn_future_local(async move {
        loop {
            let devices = gtk::gio::spawn_blocking(hid::scan).await.unwrap_or_default();
            if usb.send((Source::Hid, devices)).await.is_err() { break }
            use futures_util::FutureExt;
            futures_util::select! {
                _ = glib::timeout_future(Duration::from_secs(30)).fuse() => {},
                result = refresh.recv().fuse() => {
                    if result.is_err() { glib::timeout_future(Duration::from_secs(30)).await; }
                }
            }
        }
    });

    let bt = tx.clone();
    glib::spawn_future_local(async move {
        let Ok(conn) = crate::bus::system().await else { return };
        let Some(stream) = kit::bluez::changes(&conn).await else { return };
        let stream = kit::signals::drained(stream);
        while bt.send((Source::BlueZ, bluetooth(&conn).await)).await.is_ok() {
            loop {
                let Ok(msg) = stream.recv().await else { return };
                let Ok(msg) = msg else { continue };
                if msg.header().member().is_some_and(|m| matches!(m.as_str(), "InterfacesAdded" | "InterfacesRemoved"))
                    || msg.body().deserialize::<(String, HashMap<String, zbus::zvariant::OwnedValue>, Vec<String>)>()
                        .is_ok_and(|(iface, props, _)| iface == "org.bluez.Battery1" || props.contains_key("Connected") || props.contains_key("Alias"))
                {
                    break;
                }
            }
            glib::timeout_future(Duration::from_millis(350)).await;
            kit::signals::pending(&stream);
        }
    });

    glib::spawn_future_local(async move {
        let Ok(conn) = crate::bus::system().await else { return };
        let Ok(rule) = zbus::MatchRule::builder().msg_type(zbus::message::Type::Signal).sender(UPOWER).map(|b| b.build()) else { return };
        let Ok(stream) = zbus::MessageStream::for_match_rule(rule, &conn, Some(32)).await else { return };
        let stream = kit::signals::drained(stream);
        if tx.send((Source::UPower, scan(&conn).await)).await.is_err() { return }
        while let Ok(msg) = stream.recv().await {
            let Ok(msg) = msg else { continue };
            let member = msg.header().member().map(|m| m.to_string()).unwrap_or_default();
            if !matches!(member.as_str(), "PropertiesChanged" | "DeviceAdded" | "DeviceRemoved") {
                continue;
            }
            glib::timeout_future(Duration::from_millis(350)).await;
            kit::signals::pending(&stream);
            if tx.send((Source::UPower, scan(&conn).await)).await.is_err() { break }
        }
    });
    wake
}

pub fn summary(list: &[Gadget]) -> Option<&Gadget> {
    list.iter().filter(|g| !g.own && !g.charging && g.level <= 20).min_by_key(|g| g.level)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn headset(id: &str, level: u8) -> Gadget {
        Gadget { path: id.into(), id: id.into(), name: "Headset".into(), glyph: "headset_mic", level, charging: false, coarse: None, own: false }
    }

    #[test]
    fn independent_snapshots_prefer_upower_and_restore_fallbacks() {
        let mut sources = Batteries::default();
        let mut bt = headset("upower:aa", 42);
        bt.name = "Alias".into();
        let up = headset("upower:aa", 43);
        sources.update(Source::BlueZ, vec![bt.clone()]);
        assert_eq!(sources.update(Source::UPower, vec![up.clone()]), vec![up.clone()]);
        assert_eq!(sources.update(Source::Hid, vec![headset("usb", 55)]), vec![up]);
        assert_eq!(sources.update(Source::UPower, vec![]), vec![bt, headset("usb", 55)]);
        assert_eq!(sources.update(Source::BlueZ, vec![]), vec![headset("usb", 55)]);
    }

    #[test]
    fn identical_receivers_keep_separate_battery_histories() {
        let mut sources = Batteries::default();
        let list = sources.update(Source::Hid, vec![headset("b", 12), headset("a", 80)]);
        assert_eq!(list, vec![headset("a", 80), headset("b", 12)]);
        assert_eq!(summary(&list).unwrap().id, "b");
    }
}
