//! Who uses the camera, the microphone and the screen, for the card at the notch's lights. The
//! microphone's users are known all along (`audio`); the others are looked for when asked.

use super::{Light, Lights, holders, maps};
use crate::app::App;
use gtk::{gio, glib};
use serde_json::Value;
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::process::{Command, Stdio};
use std::rc::Rc;

/// Programs that read the screen from the compositor itself, by what the kernel calls them (at
/// most 15 letters). Digit's own recorder isn't told of here.
const READERS: [(&str, &str); 5] = [("sunshine", "Sunshine"), ("wf-recorder", "wf-recorder"), ("wl-screenrec", "wl-screenrec"), ("wayvnc", "wayvnc"), ("gpu-screen-reco", "Screen recorder")];
/// What hands the camera on to others, and isn't what uses it.
const SERVERS: [&str; 2] = ["pipewire", "wireplumber"];

/// The programs that use the camera and the screen, by their ids or names.
#[derive(Clone, Debug, Default, PartialEq)]
struct Found {
    camera: Vec<String>,
    screen: Vec<String>,
}

thread_local! {
    static FOUND: RefCell<Found> = RefCell::new(Found::default());
    static BUSY: Cell<bool> = const { Cell::new(false) };
}

fn add(list: &mut Vec<String>, name: String) {
    if !name.is_empty() && !list.contains(&name) {
        list.push(name);
    }
}

/// What the program `pid` is called.
fn program(pid: u32) -> String {
    let comm = std::fs::read_to_string(format!("/proc/{pid}/comm")).map(|c| c.trim().to_string()).unwrap_or_default();
    let exe = std::fs::read_link(format!("/proc/{pid}/exe")).ok().and_then(|p| Some(p.file_name()?.to_string_lossy().trim_end_matches(" (deleted)").to_string()));
    // Those that others run in say nothing of what it is.
    exe.filter(|e| !["electron", "python", "node", "java", "wine"].iter().any(|r| e.starts_with(r))).unwrap_or(comm)
}

/// Who gets a picture in PipeWire's `dump` of all there is, and whether it's the camera's or the
/// screen's. `name` tells what a program is called by its number.
fn pictures(dump: &Value, name: impl Fn(u32) -> String) -> Found {
    let mut found = Found::default();
    let Some(all) = dump.as_array() else { return found };
    let by_id: HashMap<u64, &Value> = all.iter().filter_map(|o| Some((o["id"].as_u64()?, o))).collect();
    let prop = |o: &Value, key: &str| match &o["info"]["props"][key] {
        Value::String(s) => s.clone(),
        Value::Number(n) => n.to_string(),
        _ => String::new(),
    };
    for link in all.iter().filter(|o| o["type"] == "PipeWire:Interface:Link" && o["info"]["state"] == "active") {
        let end = |key: &str| link["info"][key].as_u64().and_then(|id| by_id.get(&id));
        let (Some(from), Some(to)) = (end("output-node-id"), end("input-node-id")) else { continue };
        if !prop(from, "media.class").contains("Video") {
            continue;
        }
        let camera = prop(from, "media.role") == "Camera" || prop(from, "device.api").starts_with("v4l2") || prop(from, "device.api").starts_with("libcamera");
        let client = prop(to, "client.id").parse().ok().and_then(|id: u64| by_id.get(&id));
        let of = |key: &str| Some(prop(to, key)).filter(|v| !v.is_empty()).or_else(|| client.map(|c| prop(c, key))).unwrap_or_default();
        let pid = || Some(of("application.process.id")).filter(|p| !p.is_empty()).or_else(|| Some(of("pipewire.sec.pid"))).and_then(|p| p.parse().ok()).map(&name).unwrap_or_default();
        let who = [of("pipewire.access.portal.app_id"), of("application.process.binary"), pid(), of("application.name")].into_iter().find(|v| !v.is_empty()).unwrap_or_default();
        add(if camera { &mut found.camera } else { &mut found.screen }, who);
    }
    found
}

fn dump() -> Value {
    Command::new("pw-dump").stdin(Stdio::null()).stderr(Stdio::null()).output().ok().and_then(|o| serde_json::from_slice(&o.stdout).ok()).unwrap_or(Value::Null)
}

/// Whether anyone gets a picture of the screen through PipeWire now. Takes a moment.
pub fn shared() -> bool {
    !pictures(&dump(), program).screen.is_empty()
}

fn search() -> Found {
    let mut found = pictures(&dump(), program);
    for pid in holders().1.into_iter().filter(|p| maps(*p)) {
        let who = program(pid);
        if !SERVERS.contains(&who.as_str()) {
            add(&mut found.camera, who);
        }
    }
    if let Ok(procs) = std::fs::read_dir("/proc") {
        for comm in procs.flatten().filter_map(|p| std::fs::read_to_string(p.path().join("comm")).ok()) {
            if let Some((_, name)) = READERS.iter().find(|r| r.0 == comm.trim()) {
                add(&mut found.screen, name.to_string());
            }
        }
    }
    found
}

/// Looks for who uses the camera and the screen, when one of them is used.
pub fn look(app: &Rc<App>) {
    let used = {
        let l = app.lights.borrow();
        !l.camera.is_empty() || l.screen > 0 || l.record.is_some()
    };
    if !used || BUSY.replace(true) {
        return;
    }
    let weak = Rc::downgrade(app);
    glib::spawn_future_local(async move {
        let found = gio::spawn_blocking(search).await.unwrap_or_default();
        BUSY.set(false);
        if FOUND.with_borrow(|f| *f != found) {
            FOUND.set(found);
            if let Some(app) = weak.upgrade() {
                app.changed();
            }
        }
    });
}

/// What's used right now, and by whom.
pub fn uses(app: &App) -> Vec<(Light, String)> {
    let named = |list: &[String]| {
        let mut names = Vec::new();
        // What isn't an app that's installed keeps the name it goes by.
        list.iter().for_each(|id| add(&mut names, if app.apps.find(id).is_some() || !id.contains(' ') { app.apps.display_name(id) } else { id.clone() }));
        names
    };
    FOUND.with_borrow(|f| list(&app.lights.borrow(), named(&f.camera), named(&f.screen)))
}

fn list(lights: &Lights, camera: Vec<String>, screen: Vec<String>) -> Vec<(Light, String)> {
    let some = |names: Vec<String>| if names.is_empty() { "An app".to_string() } else { names.join(", ") };
    let mut out = Vec::new();
    if !lights.camera.is_empty() {
        out.push((Light::Camera, some(camera)));
    }
    let taped = lights.taped && lights.record.is_some();
    let mic: Vec<&str> = lights.mic.iter().map(String::as_str).chain(taped.then_some("Screen recorder")).collect();
    if !mic.is_empty() {
        out.push((Light::Mic, mic.join(", ")));
    }
    if let Some(mode) = lights.record {
        out.push((Light::Record(mode), match mode {
            crate::gsr::Mode::Record => "Screen recorder",
            crate::gsr::Mode::Replay => "Instant replay",
            crate::gsr::Mode::Stream => "Live stream",
        }.into()));
    }
    // Digit's own recorder has its row; others are still told of.
    let screen: Vec<String> = screen.into_iter().filter(|n| lights.record.is_none() || n != "Screen recorder").collect();
    if lights.screen > 0 || lights.record.is_some() && !screen.is_empty() {
        out.push((Light::Screen, some(screen)));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn node(id: u64, props: Value) -> Value {
        json!({ "id": id, "type": "PipeWire:Interface:Node", "info": { "props": props } })
    }

    fn link(id: u64, from: u64, to: u64, state: &str) -> Value {
        json!({ "id": id, "type": "PipeWire:Interface:Link", "info": { "output-node-id": from, "input-node-id": to, "state": state } })
    }

    #[test]
    fn those_who_get_a_picture_are_told_apart_by_what_it_is_of() {
        let dump = json!([
            node(1, json!({ "media.class": "Video/Source", "node.name": "xdg-desktop-portal-hyprland" })),
            node(2, json!({ "media.class": "Video/Source", "media.role": "Camera", "device.api": "v4l2" })),
            node(3, json!({ "media.class": "Audio/Source" })),
            node(4, json!({ "media.class": "Stream/Input/Video", "node.name": "webrtc-consume-stream", "client.id": 9 })),
            node(5, json!({ "media.class": "Stream/Input/Video", "application.process.binary": "obs" })),
            node(6, json!({ "media.class": "Stream/Input/Audio", "application.process.binary": "music" })),
            json!({ "id": 9, "type": "PipeWire:Interface:Client", "info": { "props": { "pipewire.sec.pid": 77 } } }),
            link(20, 1, 4, "active"), link(21, 1, 4, "active"), link(22, 2, 5, "active"), link(23, 1, 5, "paused"), link(24, 3, 6, "active"),
        ]);
        let found = pictures(&dump, |pid| if pid == 77 { "firefox".into() } else { String::new() });
        assert_eq!(found, Found { camera: vec!["obs".into()], screen: vec!["firefox".into()] });
        assert_eq!(pictures(&Value::Null, |_| String::new()), Found::default());
    }

    #[test]
    fn each_thing_in_use_has_a_row() {
        let mut l = Lights { mic: vec!["Discord".into(), "Firefox".into()], screen: 1, taped: true, ..Lights::default() };
        assert_eq!(list(&l, vec![], vec![]), [(Light::Mic, "Discord, Firefox".into()), (Light::Screen, "An app".into())]);
        // Digit's own recorder is told of once, and whoever shares the screen besides it too.
        let replay = crate::gsr::Mode::Replay;
        l.record = Some(replay);
        assert_eq!(list(&l, vec![], vec!["Screen recorder".into(), "Discord".into()]), [(Light::Mic, "Discord, Firefox, Screen recorder".into()), (Light::Record(replay), "Instant replay".into()), (Light::Screen, "Discord".into())]);
        l.screen = 0;
        assert_eq!(list(&l, vec![], vec!["Screen recorder".into()])[1..], [(Light::Record(replay), "Instant replay".into())]);
        assert!(list(&Lights::default(), vec![], vec!["Discord".into()]).is_empty());
    }

    #[test]
    fn digits_own_recorder_has_only_its_own_light() {
        let mut l = Lights { taped: true, record: Some(crate::gsr::Mode::Replay), ..Lights::default() };
        assert_eq!(l.shown(), [true, false, false, false]);
        l.screen = 1;
        l.mic.push("Discord".into());
        assert_eq!(l.shown(), [true, true, false, true]);
    }
}
