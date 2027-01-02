use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Duration;

pub mod blur;
pub mod edges;
mod hypr_preview;
mod niri_place;
mod niri_preview;
use hypr_preview::HyprPreview;
use niri_preview::NiriPreview;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Wm {
    Niri,
    Hyprland,
    Other,
}

pub fn which() -> Wm {
    if std::env::var_os("NIRI_SOCKET").is_some() {
        Wm::Niri
    } else if std::env::var_os("HYPRLAND_INSTANCE_SIGNATURE").is_some() {
        Wm::Hyprland
    } else {
        Wm::Other
    }
}

pub fn name() -> &'static str {
    match which() {
        Wm::Niri => "niri",
        Wm::Hyprland => "Hyprland",
        Wm::Other => "Wayland",
    }
}

#[derive(Clone, Debug, Default)]
pub struct Win {
    pub id: u64,
    pub title: String,
    pub app_id: String,
    pub focused: bool,
    pub minimized: bool,
    pub space: u64,
    pub floating: bool,
    /// Fullscreen, not just maximized. On niri only known from [`placed`], as `output` and `rect`.
    pub fullscreen: bool,
    /// Left out of screen sharing (see [`set_private`]). Only known on Hyprland.
    pub private: bool,
    pub stamp: u64,
    pub output: String,
    pub rect: Option<(f64, f64, f64, f64)>,
    pub pid: Option<u32>,
    /// What the compositor calls it in its list of toplevels too.
    pub stable: String,
    /// niri: the column it's tiled in and its place there, from 1.
    pub cell: Option<(u64, u64)>,
    /// Its workspace is laid out in columns that go on past the screen. On Hyprland only known from
    /// [`placed`].
    pub scrolls: bool,
    /// niri: the one its workspace has in focus, or would have. Only known from [`placed`].
    pub front: bool,
    /// Gap used to reconstruct the scrolling layout on niri.
    pub column_gap: Option<f64>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Ws {
    pub id: u64,
    pub idx: u64,
    pub output: String,
    pub active: bool,
    pub focused: bool,
    pub filled: bool,
    /// It's shown with a scratchpad's windows over it.
    pub covered: bool,
}

#[derive(Clone, Debug, Default)]
pub struct Output {
    pub name: String,
    pub x: f64,
    pub y: f64,
    pub focused: bool,
}

fn exchange(path: PathBuf, body: &str, timeout: Duration) -> Option<String> {
    let mut stream = UnixStream::connect(path).ok()?;
    stream.set_read_timeout(Some(timeout)).ok()?;
    stream.set_write_timeout(Some(timeout)).ok()?;
    stream.write_all(body.as_bytes()).ok()?;
    let mut out = String::new();
    stream.take(8 << 20).read_to_string(&mut out).ok()?;
    Some(out)
}

pub fn hypr_dir() -> Option<PathBuf> {
    let sig = std::env::var_os("HYPRLAND_INSTANCE_SIGNATURE")?;
    let sig = sig.to_str()?;
    if sig.is_empty() || sig.contains('/') {
        return None;
    }
    let runtime = std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from)?;
    let dir = runtime.join("hypr").join(sig);
    if dir.is_dir() { Some(dir) } else { std::env::temp_dir().join("hypr").join(sig).is_dir().then(|| std::env::temp_dir().join("hypr").join(sig)) }
}

pub fn hypr(command: &str) -> Option<String> {
    exchange(hypr_dir()?.join(".socket.sock"), command, Duration::from_millis(800))
}

static HYPR_LUA: AtomicBool = AtomicBool::new(false);

/// Hyprland with a Lua config reads `dispatch X` as `hl.dispatch(X)`, so each command carries both spellings.
fn hypr_dispatch(legacy: &str, lua: &str) -> bool {
    let ok = |r: Option<String>| r.is_some_and(|r| r.trim() == "ok");
    if !HYPR_LUA.load(Ordering::Relaxed) {
        match hypr(&format!("dispatch {legacy}")) {
            Some(r) if r.contains("hl.dispatch") => HYPR_LUA.store(true, Ordering::Relaxed),
            r => return ok(r),
        }
    }
    ok(hypr(&format!("dispatch {lua}")))
}

fn hypr_json(command: &str) -> Option<Value> {
    serde_json::from_str(&hypr(&format!("j/{command}"))?).ok()
}

pub(crate) fn niri(body: Value) -> Option<Value> {
    let path = std::env::var_os("NIRI_SOCKET")?;
    let mut stream = UnixStream::connect(path).ok()?;
    stream.set_read_timeout(Some(Duration::from_millis(800))).ok()?;
    writeln!(stream, "{body}").ok()?;
    let mut line = String::new();
    BufReader::new(stream).read_line(&mut line).ok()?;
    serde_json::from_str::<Value>(&line).ok()?.get("Ok").cloned()
}

fn text(v: &Value, key: &str) -> String {
    v.get(key).and_then(Value::as_str).unwrap_or_default().to_string()
}

fn hex(v: &Value) -> Option<u64> {
    u64::from_str_radix(v.get("address")?.as_str()?.trim_start_matches("0x"), 16).ok()
}

pub(crate) fn hypr_outputs() -> Vec<Value> {
    hypr_json("monitors").and_then(|v| v.as_array().cloned()).unwrap_or_default()
}

pub fn outputs() -> Vec<Output> {
    match which() {
        Wm::Niri => {
            let focused = focused_output();
            niri(json!("Outputs"))
                .and_then(|v| v.get("Outputs").and_then(Value::as_object).cloned())
                .map(|m| {
                    m.values()
                        .map(|o| {
                            let l = o.get("logical");
                            let at = |k: &str| l.and_then(|l| l.get(k)).and_then(Value::as_f64).unwrap_or(0.0);
                            let name = text(o, "name");
                            Output { focused: focused.as_deref() == Some(name.as_str()), name, x: at("x"), y: at("y") }
                        })
                        .collect()
                })
                .unwrap_or_default()
        }
        Wm::Hyprland => hypr_outputs()
            .iter()
            .map(|m| Output { name: text(m, "name"), x: m.get("x").and_then(Value::as_f64).unwrap_or(0.0), y: m.get("y").and_then(Value::as_f64).unwrap_or(0.0), focused: m.get("focused").and_then(Value::as_bool).unwrap_or(false) })
            .collect(),
        Wm::Other => Vec::new(),
    }
}

pub fn focused_output() -> Option<String> {
    match which() {
        Wm::Niri => niri(json!("FocusedOutput"))?.get("FocusedOutput")?.get("name")?.as_str().map(str::to_string),
        _ => outputs().into_iter().find(|o| o.focused).map(|o| o.name),
    }
}

fn hypr_minimized(client: &Value) -> bool {
    client.get("workspace").and_then(|w| w.get("name")).and_then(Value::as_str) == Some("special:minimized")
}

pub fn windows() -> Vec<Win> {
    list(false)
}

/// Whether the compositor hands out pictures of single windows, and tells where the pointer is, as
/// niri does since 26.12.
pub fn pictured() -> bool {
    match which() {
        Wm::Niri => niri(json!("Version")).is_some_and(|v| since(&text(&v, "Version"), (26, 12))),
        Wm::Hyprland => true,
        Wm::Other => false,
    }
}

/// Whether niri's `version`, "26.04 (v26.04)" say, is `least` or later.
fn since(version: &str, least: (u32, u32)) -> bool {
    let mut parts = version.split(|c: char| !c.is_ascii_digit()).filter_map(|p| p.parse().ok());
    parts.next().zip(parts.next()).is_some_and(|v| v >= least)
}

/// The windows with where they are, which niri has to be asked more for.
pub fn placed() -> Vec<Win> {
    list(true)
}

fn list(placed: bool) -> Vec<Win> {
    let told = if which() == Wm::Niri { crate::niri::windows() } else { Vec::new() };
    let mut out: Vec<Win> = match which() {
        Wm::Niri => told
            .iter()
            .filter_map(|w| {
                Some(Win {
                    id: w.get("id")?.as_u64()?,
                    title: text(w, "title"),
                    app_id: text(w, "app_id"),
                    focused: w.get("is_focused").and_then(Value::as_bool).unwrap_or(false),
                    minimized: false,
                    space: w.get("workspace_id").and_then(Value::as_u64).unwrap_or(0),
                    floating: w.get("is_floating").and_then(Value::as_bool).unwrap_or(false),
                    fullscreen: false,
                    private: false,
                    stamp: w.get("focus_timestamp").and_then(|t| Some(t.get("secs")?.as_u64()? * 1_000_000_000 + t.get("nanos")?.as_u64()?)).unwrap_or(0),
                    output: String::new(),
                    rect: None,
                    pid: w.get("pid").and_then(Value::as_u64).map(|p| p as u32),
                    stable: w.get("id")?.as_u64()?.to_string(),
                    cell: w["layout"]["pos_in_scrolling_layout"][0].as_u64().zip(w["layout"]["pos_in_scrolling_layout"][1].as_u64()),
                    scrolls: true,
                    front: false,
                    column_gap: None,
                })
            })
            .collect(),
        Wm::Hyprland => {
            let monitors = hypr_outputs();
            let spaces = if placed { hypr_json("workspaces").and_then(|v| v.as_array().cloned()).unwrap_or_default() } else { Vec::new() };
            let scrolls = |id: i64| spaces.iter().any(|w| w.get("id").and_then(Value::as_i64) == Some(id) && text(w, "tiledLayout") == "scrolling");
            let name_of = |id: i64| monitors.iter().find(|m| m.get("id").and_then(Value::as_i64) == Some(id)).map(|m| text(m, "name")).unwrap_or_default();
            hypr_json("clients")
                .and_then(|v| v.as_array().cloned())
                .unwrap_or_default()
                .iter()
                .filter(|c| c.get("mapped").and_then(Value::as_bool).unwrap_or(true) && !c.get("hidden").and_then(Value::as_bool).unwrap_or(false))
                .filter_map(|c| {
                    // Special workspaces report no id; their windows still belong in the dock.
                    let space = c.get("workspace").and_then(|w| w.get("id")).and_then(Value::as_i64).unwrap_or(0);
                    let pair = |k: &str| c.get(k).and_then(Value::as_array).map(|a| (a.first().and_then(Value::as_f64).unwrap_or(0.0), a.get(1).and_then(Value::as_f64).unwrap_or(0.0)));
                    let (at, size) = (pair("at"), pair("size"));
                    let history = c.get("focusHistoryID").and_then(Value::as_i64).unwrap_or(1000);
                    Some(Win {
                        id: hex(c)?,
                        title: text(c, "title"),
                        app_id: text(c, "class"),
                        focused: history == 0,
                        minimized: hypr_minimized(c),
                        space: if space > 0 { space as u64 } else { 0 },
                        floating: c.get("floating").and_then(Value::as_bool).unwrap_or(false),
                        fullscreen: hypr_fullscreen(c),
                        private: hypr_private(c),
                        stamp: (1_000_000 - history.clamp(0, 1_000_000)) as u64,
                        output: name_of(c.get("monitor").and_then(Value::as_i64).unwrap_or(-1)),
                        rect: at.zip(size).map(|(a, s)| (a.0, a.1, s.0, s.1)),
                        pid: c.get("pid").and_then(Value::as_i64).filter(|p| *p > 0).map(|p| p as u32),
                        stable: text(c, "stableId"),
                        cell: None,
                        scrolls: scrolls(space),
                        front: false,
                    column_gap: None,
                    })
                })
                .collect()
        }
        Wm::Other => Vec::new(),
    };
    if placed && !told.is_empty() {
        niri_place::fill(&mut out, &told);
    }
    // A game under gamescope goes by its own name, not gamescope's.
    for w in out.iter_mut().filter(|w| crate::gamescope::is_gamescope(&w.app_id)) {
        w.app_id = crate::gamescope::real_id(&w.app_id, w.pid);
    }
    out.sort_by(|a, b| b.stamp.cmp(&a.stamp));
    out
}

pub fn workspaces() -> Vec<Ws> {
    let mut out: Vec<Ws> = match which() {
        Wm::Niri => niri(json!("Workspaces"))
            .and_then(|v| v.get("Workspaces").and_then(Value::as_array).cloned())
            .unwrap_or_default()
            .iter()
            .filter_map(|w| {
                Some(Ws {
                    id: w.get("id")?.as_u64()?,
                    idx: w.get("idx")?.as_u64()?,
                    output: text(w, "output"),
                    active: w.get("is_active").and_then(Value::as_bool).unwrap_or(false),
                    focused: w.get("is_focused").and_then(Value::as_bool).unwrap_or(false),
                    filled: w.get("active_window_id").is_some_and(|v| !v.is_null()),
                    covered: false,
                })
            })
            .collect(),
        Wm::Hyprland => {
            let monitors = hypr_outputs();
            let shown: Vec<(String, i64, bool)> = monitors.iter().map(|m| (text(m, "name"), m.get("activeWorkspace").and_then(|w| w.get("id")).and_then(Value::as_i64).unwrap_or(0), m.get("focused").and_then(Value::as_bool).unwrap_or(false))).collect();
            let over: Vec<String> = monitors.iter().filter(|m| m.get("specialWorkspace").is_some_and(|s| !text(s, "name").is_empty())).map(|m| text(m, "name")).collect();
            hypr_json("workspaces")
                .and_then(|v| v.as_array().cloned())
                .unwrap_or_default()
                .iter()
                .filter_map(|w| {
                    let id = w.get("id")?.as_i64().filter(|i| *i > 0)?;
                    let output = text(w, "monitor");
                    let on = shown.iter().find(|s| s.0 == output);
                    let active = on.is_some_and(|s| s.1 == id);
                    Some(Ws { id: id as u64, idx: id as u64, active, focused: active && on.is_some_and(|s| s.2), filled: w.get("windows").and_then(Value::as_u64).unwrap_or(0) > 0, covered: active && over.contains(&output), output })
                })
                .collect()
        }
        Wm::Other => Vec::new(),
    };
    out.sort_by(|a, b| a.output.cmp(&b.output).then(a.idx.cmp(&b.idx)));
    out
}

/// The actual focused client. A focus-history entry may remain after focus is lost.
pub fn active_window_id() -> Option<u64> {
    match which() {
        Wm::Hyprland => hex(&hypr_json("activewindow")?),
        Wm::Niri => crate::niri::focused_window()?.get("id")?.as_u64(),
        Wm::Other => None,
    }
}

pub fn focused_window() -> Option<Win> {
    windows().into_iter().find(|w| w.focused)
}

pub fn focus(id: u64) -> bool {
    match which() {
        Wm::Niri => niri(json!({ "Action": { "FocusWindow": { "id": id } } })).is_some(),
        Wm::Hyprland => {
            let focused = hypr_dispatch(&format!("focuswindow address:0x{id:x}"), &format!("hl.dsp.focus({{ window = \"address:0x{id:x}\" }})"));
            // Focus alone leaves a floating window behind the ones over it.
            if focused {
                hypr_dispatch(&format!("alterzorder top,address:0x{id:x}"), &format!("hl.dsp.window.alter_zorder({{ mode = \"top\", window = \"address:0x{id:x}\" }})"));
            }
            focused
        }
        Wm::Other => false,
    }
}

static HOLDS: AtomicU64 = AtomicU64::new(0);
static FOLLOW_MOUSE: Mutex<Option<i64>> = Mutex::new(None);

fn set_follow_mouse(value: i64) {
    hypr(&format!("eval hl.config({{ input = {{ follow_mouse = {value} }} }})"));
}

/// Hyprland: for this long the pointer can't move focus, only a click can. Asking again extends it.
pub fn hold_pointer_focus(span: Duration) {
    if which() != Wm::Hyprland {
        return;
    }
    let hold = HOLDS.fetch_add(1, Ordering::Relaxed) + 1;
    let Ok(mut before) = FOLLOW_MOUSE.lock() else { return };
    if before.is_none() {
        *before = hypr_json("getoption input:follow_mouse").and_then(|o| o.get("int")?.as_i64());
        if before.is_none_or(|value| value == 0) {
            *before = None;
            return;
        }
        set_follow_mouse(0);
    }
    drop(before);
    std::thread::spawn(move || {
        std::thread::sleep(span);
        if HOLDS.load(Ordering::Relaxed) == hold {
            release_pointer_focus();
        }
    });
}

pub fn release_pointer_focus() {
    let before = FOLLOW_MOUSE.lock().ok().and_then(|mut before| before.take());
    if let Some(value) = before {
        set_follow_mouse(value);
    }
}

/// Hyprland: the tiled window `id` trades places with `other`, and the pointer stays.
pub fn swap(id: u64, other: u64) -> bool {
    if which() != Wm::Hyprland {
        return false;
    }
    let warps = hypr_json("getoption cursor:no_warps").is_some_and(|o| o["int"] == 0 || o["bool"] == false);
    let keep = |on: bool| if warps { hypr(&format!("eval hl.config({{ cursor = {{ no_warps = {on} }} }})")); };
    keep(true);
    let done = hypr_dispatch(&format!("swapwindow address:0x{other:x}"), &format!("hl.dsp.window.swap({{ with = \"address:0x{other:x}\", window = \"address:0x{id:x}\" }})"));
    keep(false);
    done
}

/// niri: moves the window `id` to a column of its own on the workspace `space`, before the column
/// `at` of the others there. The workspace in front stays.
pub fn put_column(id: u64, space: u64, at: usize) -> bool {
    if which() != Wm::Niri {
        return false;
    }
    let act = |action: Value| niri(json!({ "Action": action })).is_some();
    let front = workspaces().into_iter().find(|w| w.focused).map(|w| w.id);
    let Some(from) = windows().into_iter().find(|w| w.id == id).map(|w| w.space) else { return false };
    if from != space && !move_to_space(id, space) {
        return false;
    }
    let all = windows();
    let column = |w: &Win| w.cell.map(|c| c.0);
    let Some(own) = all.iter().find(|w| w.id == id).and_then(column) else { return false };
    // Out of a column it shares.
    if all.iter().any(|w| w.id != id && w.space == space && column(w) == Some(own)) && !act(json!({ "ConsumeOrExpelWindowRight": { "id": id } })) {
        return false;
    }
    // Only the focused column moves.
    let done = focus(id) && act(json!({ "MoveColumnToIndex": { "index": at + 1 } }));
    if let Some(front) = front.filter(|f| *f != space) {
        focus_space(front);
    }
    done
}

pub fn close(id: u64) -> bool {
    match which() {
        Wm::Niri => niri(json!({ "Action": { "CloseWindow": { "id": id } } })).is_some(),
        Wm::Hyprland => hypr_dispatch(&format!("closewindow address:0x{id:x}"), &format!("hl.dsp.window.close({{ window = \"address:0x{id:x}\" }})")),
        Wm::Other => false,
    }
}

/// Hyprland: does to the window `id` what the shortcut `act` does to the focused one, which stays
/// where it is. Only for what [`Win::aims`](crate::keybinds::Win::aims) at a window by itself.
pub fn act_on(id: u64, act: crate::keybinds::Win) -> bool {
    use crate::keybinds::{Dir, Win as Act};
    if which() != Wm::Hyprland {
        return false;
    }
    let at = format!("address:0x{id:x}");
    let (legacy, lua) = match act {
        Act::Close => return close(id),
        Act::Minimize => (format!("movetoworkspacesilent special:minimized,{at}"), "window.move({ workspace = \"special:minimized\", follow = false".to_string()),
        Act::ToScratchpad => (format!("movetoworkspacesilent special:scratchpad,{at}"), "window.move({ workspace = \"special:scratchpad\", follow = false".to_string()),
        Act::ToMonitor(by) => (format!("movewindow mon:{by:+},silent"), format!("window.move({{ monitor = \"{by:+}\", follow = false")),
        Act::Float => (format!("togglefloating {at}"), "window.float({ action = \"toggle\"".to_string()),
        Act::Pseudo => (format!("pseudo {at}"), "window.pseudo({ action = \"toggle\"".to_string()),
        Act::Pin => (format!("pin {at}"), "window.pin({ action = \"toggle\"".to_string()),
        Act::Group => ("togglegroup".to_string(), "group.toggle({ toggle = true".to_string()),
        Act::Maximize => ("fullscreen 1".to_string(), "window.fullscreen({ mode = \"maximized\"".to_string()),
        Act::Fullscreen => ("fullscreen 0".to_string(), "window.fullscreen({ mode = \"fullscreen\"".to_string()),
        Act::Move(d) => ("movewindow".to_string(), format!("window.move({{ direction = \"{}\"", d.name())),
        Act::Grow(d) => {
            let (x, y) = match d {
                Dir::Left => (-80, 0),
                Dir::Right => (80, 0),
                Dir::Up => (0, -80),
                Dir::Down => (0, 80),
            };
            (format!("resizewindowpixel {x} {y},{at}"), format!("window.resize({{ x = {x}, y = {y}, relative = true"))
        }
        _ => return false,
    };
    hypr_dispatch(&legacy, &format!("hl.dsp.{lua}, window = \"{at}\" }})"))
}

pub fn focus_space(id: u64) -> bool {
    match which() {
        Wm::Niri => niri(json!({ "Action": { "FocusWorkspace": { "reference": { "Id": id } } } })).is_some(),
        Wm::Hyprland => hypr_dispatch(&format!("workspace {id}"), &format!("hl.dsp.focus({{ workspace = {id} }})")),
        Wm::Other => false,
    }
}

/// An index can create a Hyprland workspace; niri clamps it to its trailing empty slot.
pub fn focus_space_index(index: u64, output: &str) -> bool {
    match which() {
        Wm::Niri => {
            if niri(json!({ "Action": { "FocusMonitor": { "output": output } } })).is_none() { return false; }
            niri(json!({ "Action": { "FocusWorkspace": { "reference": { "Index": index } } } })).is_some()
        }
        Wm::Hyprland => {
            if !hypr_dispatch(&format!("focusmonitor {output}"), &format!("hl.dsp.focus({{ monitor = {} }})", serde_json::to_string(output).unwrap_or_default())) { return false; }
            focus_space(index)
        },
        Wm::Other => false,
    }
}

/// Select the panel's output before sending niri an index reference.
pub fn move_to_space_index(id: u64, index: u64, output: &str) -> bool {
    match which() {
        Wm::Niri => {
            if niri(json!({ "Action": { "FocusMonitor": { "output": output } } })).is_none() { return false; }
            niri(json!({ "Action": { "MoveWindowToWorkspace": { "window_id": id, "reference": { "Index": index }, "focus": false } } })).is_some()
        }
        Wm::Hyprland => move_to_space(id, index),
        Wm::Other => false,
    }
}

/// Moves a window to another workspace without following it there.
pub fn move_to_space(id: u64, space: u64) -> bool {
    match which() {
        Wm::Niri => niri(json!({ "Action": { "MoveWindowToWorkspace": { "window_id": id, "reference": { "Id": space }, "focus": false } } })).is_some(),
        Wm::Hyprland => hypr_dispatch(
            &format!("movetoworkspacesilent {space},address:0x{id:x}"),
            &format!("hl.dsp.window.move({{ workspace = {space}, follow = false, window = \"address:0x{id:x}\" }})"),
        ),
        Wm::Other => false,
    }
}

/// Whether the workspace shown on `output` has a fullscreen window.
pub fn fullscreen_on(output: &str) -> bool {
    match which() {
        Wm::Niri => niri_fullscreen(output).unwrap_or(false),
        Wm::Hyprland => {
            let Some(id) = hypr_outputs().iter().find(|m| text(m, "name") == output).and_then(|m| m.get("activeWorkspace")?.get("id")?.as_i64()) else { return false };
            hypr_json("clients").and_then(|v| v.as_array().cloned()).unwrap_or_default().iter().any(|c| hypr_fullscreen_on(c, id))
        }
        Wm::Other => false,
    }
}

/// Whether the Hyprland client `c` is fullscreen on the workspace `id`. A maximized window
/// isn't: the workspace's own `hasfullscreen` counts it too, so the client's mode is read, where
/// maximized is 1 and fullscreen 2.
fn hypr_fullscreen_on(c: &Value, id: i64) -> bool {
    c.get("workspace").and_then(|w| w.get("id")).and_then(Value::as_i64) == Some(id) && hypr_fullscreen(c)
}

fn hypr_fullscreen(c: &Value) -> bool {
    c.get("fullscreen").and_then(Value::as_i64).is_some_and(|m| m & 2 != 0)
}

fn niri_fullscreen(output: &str) -> Option<bool> {
    let spaces = niri(json!("Workspaces"))?;
    let active = spaces.get("Workspaces")?.as_array()?.iter().find(|w| text(w, "output") == output && w.get("is_active").and_then(Value::as_bool) == Some(true))?.get("active_window_id")?.as_u64()?;
    let outputs = niri(json!("Outputs"))?;
    let logical = outputs.get("Outputs")?.get(output)?.get("logical")?;
    let (w, h) = (logical.get("width")?.as_f64()?, logical.get("height")?.as_f64()?);
    let windows = niri(json!("Windows"))?;
    let size = windows.get("Windows")?.as_array()?.iter().find(|v| v.get("id").and_then(Value::as_u64) == Some(active))?.get("layout")?.get("window_size")?.as_array()?.clone();
    let (ww, wh) = (size.first()?.as_f64()?, size.get(1)?.as_f64()?);
    Some(ww >= w - 1.0 && wh >= h - 1.0)
}

/// The start of the name of the workspace kept empty to show the desktop. Each screen has its
/// own, as a workspace is only ever on one.
const DESKTOP: &str = "digit-desktop-";

/// The workspace each screen showed before its desktop.
static BEFORE_DESKTOP: Mutex<std::collections::BTreeMap<String, String>> = Mutex::new(std::collections::BTreeMap::new());

/// Where showing or leaving the desktop of `output` goes from the workspace (`id`, `name`), and
/// what to remember to come back to.
fn desktop_step(output: &str, (id, name): (i64, &str), before: Option<String>) -> (String, Option<String>) {
    if name.starts_with(DESKTOP) {
        (before.unwrap_or_else(|| "1".into()), None)
    } else {
        let here = if id > 0 { id.to_string() } else { format!("name:{name}") };
        (format!("name:{DESKTOP}{output}"), Some(here))
    }
}

/// Shows the desktop on `output`, or goes back to the workspace it showed before. Hyprland only.
pub fn show_desktop(output: &str) -> bool {
    if which() != Wm::Hyprland {
        return false;
    }
    let Ok(mut before) = BEFORE_DESKTOP.lock() else { return false };
    let Some(monitor) = hypr_outputs().into_iter().find(|m| text(m, "name") == output) else { return false };
    let Some(active) = monitor.get("activeWorkspace") else { return false };
    let active = (active.get("id").and_then(Value::as_i64).unwrap_or(0), text(active, "name"));
    let quoted = |s: &str| serde_json::to_string(s).unwrap_or_default();
    hypr_dispatch(&format!("focusmonitor {output}"), &format!("hl.dsp.focus({{ monitor = {} }})", quoted(output)));
    let special = monitor.get("specialWorkspace").map(|s| text(s, "name")).unwrap_or_default();
    if !special.is_empty() {
        let closed = toggle_special(special.strip_prefix("special:").unwrap_or(&special));
        // The desktop was under it: it shows now.
        if active.1.starts_with(DESKTOP) {
            return closed;
        }
    }
    let (to, remember) = desktop_step(output, (active.0, &active.1), before.get(output).cloned().or_else(|| first_on(output)));
    let went = hypr_dispatch(&format!("focusworkspaceoncurrentmonitor {to}"), &format!("hl.dsp.focus({{ workspace = {}, on_current_monitor = true }})", quoted(&to)));
    if went {
        match remember {
            Some(here) => before.insert(output.to_string(), here),
            None => before.remove(output),
        };
    }
    went
}

/// The first workspace of `output`, to go back to when it isn't known which one showed before.
fn first_on(output: &str) -> Option<String> {
    workspaces().into_iter().find(|w| w.output == output).map(|w| w.id.to_string())
}

/// The window a Hyprland event says has come to the workspace of a screen's desktop, and that
/// screen: opened there, or moved as one brought back from being minimized is.
fn on_desktop<'a>(event: &str, data: &'a str) -> Option<(u64, &'a str)> {
    let mut parts = data.split(',');
    let id = u64::from_str_radix(parts.next()?.trim_start_matches("0x"), 16).ok()?;
    let space = match event {
        "openwindow" => parts.next()?,
        "movewindowv2" => parts.nth(1)?,
        _ => return None,
    };
    Some((id, space.strip_prefix("name:").unwrap_or(space).strip_prefix(DESKTOP)?))
}

/// Keeps the desktop empty: a window that comes to it goes on to the workspace that showed
/// before, and that shows again with it.
pub fn leave_desktop(event: &str, data: &str) {
    let Some((id, output)) = on_desktop(event, data) else { return };
    let back = BEFORE_DESKTOP.lock().ok().and_then(|mut b| b.remove(output)).or_else(|| first_on(output)).unwrap_or_else(|| "1".into());
    hypr_dispatch(
        &format!("movetoworkspace {back},address:0x{id:x}"),
        &format!("hl.dsp.window.move({{ workspace = {}, follow = true, window = \"address:0x{id:x}\" }})", serde_json::to_string(&back).unwrap_or_default()),
    );
}

/// A Hyprland special workspace (scratchpad) that currently holds windows.
#[derive(Clone, Debug, Default)]
pub struct Special {
    pub name: String,
    pub output: String,
    pub shown: bool,
    pub apps: Vec<String>,
}

pub fn specials() -> Vec<Special> {
    if which() != Wm::Hyprland {
        return Vec::new();
    }
    let shown: Vec<String> = hypr_outputs().iter().filter_map(|m| m.get("specialWorkspace").map(|s| text(s, "name"))).filter(|n| !n.is_empty()).collect();
    let clients = hypr_json("clients").and_then(|v| v.as_array().cloned()).unwrap_or_default();
    let mut out: Vec<Special> = hypr_json("workspaces")
        .and_then(|v| v.as_array().cloned())
        .unwrap_or_default()
        .iter()
        .filter(|w| !text(w, "name").starts_with(DESKTOP))
        .filter(|w| text(w, "name").starts_with("special:") || w.get("id").and_then(Value::as_i64).is_some_and(|i| i < 0))
        .map(|w| {
            let full = text(w, "name");
            let apps = clients.iter().filter(|c| c.get("workspace").is_some_and(|s| text(s, "name") == full)).map(|c| text(c, "class")).collect();
            Special { name: full.strip_prefix("special:").unwrap_or(&full).to_string(), output: text(w, "monitor"), shown: shown.contains(&full), apps }
        })
        .filter(|s| !s.apps.is_empty())
        .collect();
    out.sort_by(|a, b| a.name.cmp(&b.name));
    out
}

pub fn toggle_special(name: &str) -> bool {
    let arg = if name == "special" { String::new() } else { name.to_string() };
    hypr_dispatch(&format!("togglespecialworkspace {arg}"), &format!("hl.dsp.workspace.toggle_special({})", serde_json::to_string(&arg).unwrap_or_default()))
}

/// Where a window opened by dragging an app out of the dock goes: the center
/// floats it, anywhere else on the screen leaves it to the workspace's layout.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Zone {
    Float,
    Tiled,
}

impl Zone {
    /// The zone under a point of a `w` x `h` screen; none off the screen.
    pub fn at(x: f64, y: f64, w: f64, h: f64) -> Option<Self> {
        if !(0.0..w).contains(&x) || !(0.0..h).contains(&y) {
            return None;
        }
        let center = (0.35..=0.65).contains(&(x / w)) && (0.3..=0.7).contains(&(y / h));
        Some(if center { Self::Float } else { Self::Tiled })
    }
}

/// Whether an app dragged out of the dock can open where it's dropped.
pub fn can_place() -> bool {
    matches!(which(), Wm::Hyprland | Wm::Niri)
}

/// Shows where a dropped app's window goes, from the compositor's state as the drag began.
pub enum Preview {
    Hypr(HyprPreview),
    Niri(NiriPreview),
}

impl Preview {
    /// `moving` is the window that is moved, when the drop opens no new one. `work` is the part
    /// of the screen that windows get, which only Hyprland tells itself.
    pub fn read(output: &str, moving: Option<u64>, work: [f64; 4]) -> Option<Self> {
        match which() {
            Wm::Hyprland => HyprPreview::read(output, moving).map(Self::Hypr),
            Wm::Niri => NiriPreview::read(output, moving, work).map(Self::Niri),
            Wm::Other => None,
        }
    }

    pub fn rect(&self, zone: Zone, pointer: (f64, f64)) -> Option<[f64; 4]> {
        match self {
            Self::Hypr(p) => p.rect(zone, pointer),
            Self::Niri(p) => p.rect(zone),
        }
    }
}

/// Where a floating window opened from the dock goes in the work area `[x, y, w, h]`.
pub fn float_rect([x, y, w, h]: [f64; 4]) -> [f64; 4] {
    let [fx, fy, fw, fh] = FLOAT;
    [(x + w * fx).round(), (y + h * fy).round(), (w * fw).round(), (h * fh).round()]
}

const FLOAT: [f64; 4] = [0.23, 0.19, 0.54, 0.62];

/// Moves the window `id` to the workspace shown on `output`: from any other one with `any`,
/// else only from another screen.
fn niri_send(id: u64, output: &str, any: bool) -> Option<()> {
    let (windows, spaces) = (windows(), workspaces());
    let from = windows.iter().find(|w| w.id == id)?.space;
    let to = spaces.iter().find(|w| w.output == output && w.active)?.id;
    let here = spaces.iter().any(|w| w.id == from && w.output == output);
    if from != to && (any || !here) && !move_to_space(id, to) {
        return None;
    }
    Some(())
}

fn niri_place(id: u64, zone: Zone) -> bool {
    let act = |action: Value| niri(json!({ "Action": action })).is_some();
    if zone == Zone::Tiled {
        return act(json!({ "MoveWindowToTiling": { "id": id } }));
    }
    // niri takes shares of the work area as percentages.
    let [x, y, w, h] = FLOAT.map(|f| json!({ "SetProportion": f * 100.0 }));
    act(json!({ "MoveWindowToFloating": { "id": id } }))
        && act(json!({ "SetWindowWidth": { "id": id, "change": w } }))
        && act(json!({ "SetWindowHeight": { "id": id, "change": h } }))
        && act(json!({ "MoveFloatingWindow": { "id": id, "x": x, "y": y } }))
}

fn hypr_monitor(output: &str) -> Option<Value> {
    hypr_outputs().into_iter().find(|m| m["name"].as_str() == Some(output))
}

fn hypr_work_area(monitor: &Value) -> Option<[f64; 4]> {
    let scale = monitor["scale"].as_f64().filter(|s| *s > 0.0)?;
    let (mut w, mut h) = (monitor["width"].as_f64()?, monitor["height"].as_f64()?);
    if matches!(monitor["transform"].as_u64()?, 1 | 3 | 5 | 7) {
        std::mem::swap(&mut w, &mut h);
    }
    let reserved = monitor["reserved"].as_array()?;
    let [left, top, right, bottom] = <&[Value; 4]>::try_from(reserved.as_slice()).ok()?;
    let (x, y) = (left.as_f64()?, top.as_f64()?);
    let (w, h) = ((w / scale).round() - x - right.as_f64()?, (h / scale).round() - y - bottom.as_f64()?);
    (w > 0.0 && h > 0.0).then_some([x, y, w, h])
}

/// Puts the window `id` on `output`'s workspace: floating in the middle for `Zone::Float`,
/// tiled by the layout otherwise.
pub fn place(id: u64, zone: Zone, output: &str) -> bool {
    if which() == Wm::Niri {
        return niri_send(id, output, false).is_some() && niri_place(id, zone);
    }
    if which() != Wm::Hyprland {
        return false;
    }
    let Some(monitor) = hypr_monitor(output) else { return false };
    let Some(monitor_id) = monitor["id"].as_i64() else { return false };
    let Some(clients) = hypr_json("clients") else { return false };
    let Some(client) = clients.as_array().and_then(|list| list.iter().find(|c| hex(c) == Some(id))) else { return false };
    let address = format!("address:0x{id:x}");

    if client["monitor"].as_i64() != Some(monitor_id) {
        let workspace = &monitor["activeWorkspace"];
        let Some(selector) = workspace["id"].as_i64().filter(|i| *i > 0).map(|i| i.to_string())
            .or_else(|| workspace["name"].as_str().filter(|s| !s.is_empty()).map(|s| format!("name:{s}")))
        else { return false };
        if !hypr_dispatch(
            &format!("movetoworkspacesilent {selector},{address}"),
            &format!(r#"hl.dsp.window.move({{ monitor = "{monitor_id}", follow = false, window = "{address}" }})"#),
        ) {
            return false;
        }
    }

    let fullscreen = client["fullscreen"].as_i64().unwrap_or(0);
    if fullscreen != 0 {
        if !HYPR_LUA.load(Ordering::Relaxed) && !focus(id) {
            return false;
        }
        if !hypr_dispatch("fullscreenstate 0 0", &format!(r#"hl.dsp.window.fullscreen_state({{ internal = 0, client = 0, action = "set", window = "{address}" }})"#)) {
            return false;
        }
    }

    if zone == Zone::Tiled {
        return client["floating"].as_bool() == Some(false) || hypr_dispatch(
            &format!("settiled {address}"),
            &format!(r#"hl.dsp.window.float({{ action = "unset", window = "{address}" }})"#),
        );
    }

    let Some(area) = hypr_work_area(&monitor) else { return false };
    let Some((output_x, output_y)) = monitor["x"].as_f64().zip(monitor["y"].as_f64()) else { return false };
    let [x, y, w, h] = float_rect(area);
    let (x, y) = ((output_x + x).round(), (output_y + y).round());
    hypr_dispatch(&format!("setfloating {address}"), &format!(r#"hl.dsp.window.float({{ action = "set", window = "{address}" }})"#))
        && hypr_dispatch(&format!("resizewindowpixel exact {w} {h},{address}"), &format!(r#"hl.dsp.window.resize({{ x = {w}, y = {h}, relative = false, window = "{address}" }})"#))
        && hypr_dispatch(&format!("movewindowpixel exact {x} {y},{address}"), &format!(r#"hl.dsp.window.move({{ x = {x}, y = {y}, relative = false, window = "{address}" }})"#))
}

/// The output the pointer is on, and where, from that output's top left corner. Only Hyprland
/// tells.
pub fn pointer() -> Option<(String, f64, f64)> {
    if which() != Wm::Hyprland {
        return None;
    }
    let at = hypr_json("cursorpos")?;
    under(&hypr_outputs(), at["x"].as_f64()?, at["y"].as_f64()?)
}

fn under(outputs: &[Value], x: f64, y: f64) -> Option<(String, f64, f64)> {
    outputs.iter().find_map(|m| {
        let scale = m["scale"].as_f64().filter(|s| *s > 0.0)?;
        let (mut w, mut h) = (m["width"].as_f64()? / scale, m["height"].as_f64()? / scale);
        if matches!(m["transform"].as_u64(), Some(1 | 3 | 5 | 7)) {
            std::mem::swap(&mut w, &mut h);
        }
        let (x, y) = (x - m["x"].as_f64()?, y - m["y"].as_f64()?);
        ((0.0..w).contains(&x) && (0.0..h).contains(&y)).then(|| Some((m["name"].as_str()?.to_string(), x, y)))?
    })
}

/// Where the pointer is on `output`, from its top left corner.
pub fn pointer_on(output: &str) -> Option<(f64, f64)> {
    if which() != Wm::Hyprland {
        return None;
    }
    let (monitor, at) = (hypr_monitor(output)?, hypr_json("cursorpos")?);
    Some((at["x"].as_f64()? - monitor["x"].as_f64()?, at["y"].as_f64()? - monitor["y"].as_f64()?))
}

/// Moves the window `id` to the workspace shown on `output`, then places it as `place` does.
pub fn bring(id: u64, zone: Zone, output: &str) -> bool {
    if which() == Wm::Niri {
        return niri_send(id, output, true).is_some() && niri_place(id, zone) && focus(id);
    }
    if which() != Wm::Hyprland {
        return false;
    }
    let Some(monitor) = hypr_monitor(output) else { return false };
    let Some(clients) = hypr_json("clients") else { return false };
    let Some(client) = clients.as_array().and_then(|list| list.iter().find(|c| hex(c) == Some(id))) else { return false };
    let Some(space) = hypr_shown_space(&monitor) else { return false };
    let name = |v: &Value| v["name"].as_str().map(str::to_owned);
    if name(&client["workspace"]) != name(space) {
        let Some(selector) = hypr_space_selector(space) else { return false };
        let address = format!("address:0x{id:x}");
        // As the other dispatchers here: a numbered workspace as a number, a named one as text.
        let lua = if selector.parse::<u64>().is_ok() { selector.clone() } else { serde_json::to_string(&selector).unwrap_or_default() };
        if !hypr_dispatch(
            &format!("movetoworkspacesilent {selector},{address}"),
            &format!(r#"hl.dsp.window.move({{ workspace = {lua}, follow = false, window = "{address}" }})"#),
        ) {
            return false;
        }
    }
    place(id, zone, output) && focus(id)
}

/// The workspace a new window opens on: the special one shown over a screen, else its own.
fn hypr_shown_space(monitor: &Value) -> Option<&Value> {
    [&monitor["specialWorkspace"], &monitor["activeWorkspace"]].into_iter().find(|w| w["name"].as_str().is_some_and(|n| !n.is_empty()))
}

fn hypr_space_selector(space: &Value) -> Option<String> {
    let name = space["name"].as_str().filter(|n| !n.is_empty())?;
    Some(match space["id"].as_i64() {
        Some(id) if id > 0 => id.to_string(),
        _ if name.starts_with("special:") => name.to_owned(),
        _ => format!("name:{name}"),
    })
}

/// Restore to the focused monitor's normal workspace, then focus without opening a special workspace.
pub fn restore(id: u64) -> bool {
    if which() != Wm::Hyprland { return false; }
    let Some(monitor) = hypr_outputs().into_iter().find(|m| m.get("focused").and_then(Value::as_bool) == Some(true)) else { return false };
    let Some(space) = monitor.get("activeWorkspace").and_then(|w| w.get("id")).and_then(Value::as_i64).filter(|id| *id > 0) else { return false };
    // Close first: moving the last special window can close its overlay automatically.
    if let Some(name) = monitor.get("specialWorkspace").and_then(|w| w.get("name")).and_then(Value::as_str).filter(|s| !s.is_empty()) {
        if !toggle_special(name.strip_prefix("special:").unwrap_or(name)) { return false; }
    }
    if !move_to_space(id, space as u64) { return false; }
    focus(id)
}

/// Silently minimize a known Hyprland window without switching workspaces.
pub fn minimize_window(id: u64) -> bool {
    if which() != Wm::Hyprland { return false; }
    let Some(clients) = hypr_json("clients").and_then(|v| v.as_array().cloned()) else { return false };
    let Some(client) = clients.iter().find(|c| hex(c) == Some(id)) else { return false };
    if hypr_minimized(client) || client.get("mapped").and_then(Value::as_bool) == Some(false) { return false; }
    hypr_dispatch(
        &format!("movetoworkspacesilent special:minimized,address:0x{id:x}"),
        &format!("hl.dsp.window.move({{ workspace = \"special:minimized\", follow = false, window = \"address:0x{id:x}\" }})"),
    )
}

pub fn minimize(app_id: &str) -> bool {
    let Some(me) = focused_window().filter(|w| w.app_id == app_id) else { return false };
    match which() {
        Wm::Niri => {
            let spaces = workspaces();
            let output = spaces.iter().find(|w| w.id == me.space).map(|w| w.output.clone());
            let target = spaces.iter().filter(|w| Some(&w.output) == output.as_ref()).max_by_key(|w| w.idx).map(|w| w.id);
            match target {
                Some(t) if t != me.space => niri(json!({ "Action": { "MoveWindowToWorkspace": { "window_id": me.id, "reference": { "Id": t }, "focus": false } } })).is_some(),
                _ => false,
            }
        }
        Wm::Hyprland => minimize_window(me.id),
        Wm::Other => false,
    }
}

pub fn version() -> Option<String> {
    let run = |argv: &[&str]| std::process::Command::new(argv[0]).args(&argv[1..]).stderr(std::process::Stdio::null()).output().ok().filter(|o| o.status.success()).map(|o| String::from_utf8_lossy(&o.stdout).lines().next().unwrap_or("").trim().to_string());
    match which() {
        Wm::Niri => run(&["niri", "--version"]),
        Wm::Hyprland => hypr_json("version").and_then(|v| v.get("tag").and_then(Value::as_str).map(|t| format!("Hyprland {t}"))),
        Wm::Other => None,
    }
}

/// The Hyprland tag of windows left out of screen sharing: `digit-rules.lua` hides them by it.
pub const HIDDEN: &str = "digit-hidden";
/// The tag of a window shown again by hand, which the rules in Settings then leave alone.
pub const SHOWN: &str = "digit-shown";

/// A tag a window rule gave ends in a star.
fn hypr_private(c: &Value) -> bool {
    c.get("tags").and_then(Value::as_array).is_some_and(|t| t.iter().filter_map(Value::as_str).any(|t| t.trim_end_matches('*') == HIDDEN))
}

/// Whether single windows can be left out of screen sharing: niri only does it by rule.
pub fn can_hide() -> bool {
    which() == Wm::Hyprland
}

/// Leaves a window out of screen sharing, or shows it there again. False when it isn't so after.
pub fn set_private(id: u64, on: bool) -> bool {
    if !can_hide() { return false; }
    let is = |want: &str| hypr(&format!("getprop address:0x{id:x} no_screen_share")).is_some_and(|r| r.trim() == want);
    if on {
        // A rule may hide it already. The tag alone hides nothing where digit's rules aren't loaded.
        let done = hypr_tag(id, '-', SHOWN) && (is("true") || hypr_tag(id, '+', HIDDEN) && is("true"));
        if !done {
            hypr_tag(id, '-', HIDDEN);
        }
        return done;
    }
    // Only a window a rule still hides is marked as shown.
    if !hypr_tag(id, '-', HIDDEN) { return false; }
    is("false") || hypr_tag(id, '+', SHOWN) && is("false")
}

fn hypr_tag(id: u64, sign: char, tag: &str) -> bool {
    hypr_dispatch(&format!("tagwindow {sign}{tag} address:0x{id:x}"), &format!("hl.dsp.window.tag({{ tag = \"{sign}{tag}\", window = \"address:0x{id:x}\" }})"))
}

/// Forgets which of `app`'s windows were shown again by hand (every app's when empty), so a rule
/// that was just made to hide them does.
pub fn forget_shown(app: &str) {
    if !can_hide() { return; }
    for w in windows().iter().filter(|w| app.is_empty() || w.app_id == app) {
        hypr_tag(w.id, '-', SHOWN);
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum WinAct {
    Fullscreen,
    Maximize,
    Float,
    Center,
    NextOutput,
}

pub fn window_act(id: u64, act: WinAct) -> bool {
    match which() {
        Wm::Niri => {
            let body = match act {
                WinAct::Fullscreen => json!({ "Action": { "FullscreenWindow": { "id": id } } }),
                WinAct::Float => json!({ "Action": { "ToggleWindowFloating": { "id": id } } }),
                WinAct::Center => json!({ "Action": { "CenterWindow": { "id": id } } }),
                WinAct::Maximize | WinAct::NextOutput => {
                    niri(json!({ "Action": { "FocusWindow": { "id": id } } }));
                    if act == WinAct::Maximize { json!({ "Action": { "MaximizeColumn": {} } }) } else { json!({ "Action": { "MoveWindowToMonitorNext": {} } }) }
                }
            };
            niri(body).is_some()
        }
        Wm::Hyprland => {
            let addr = format!("address:0x{id:x}");
            let _ = hypr_dispatch(&format!("focuswindow {addr}"), &format!("hl.dsp.focus({{ window = \"{addr}\" }})"));
            let (legacy, lua) = match act {
                WinAct::Fullscreen => ("fullscreen 0".to_string(), format!("hl.dsp.window.fullscreen({{ mode = \"fullscreen\", window = \"{addr}\" }})")),
                WinAct::Maximize => ("fullscreen 1".to_string(), format!("hl.dsp.window.fullscreen({{ mode = \"maximized\", window = \"{addr}\" }})")),
                WinAct::Float => (format!("togglefloating {addr}"), format!("hl.dsp.window.float({{ window = \"{addr}\" }})")),
                WinAct::Center => ("centerwindow".to_string(), format!("hl.dsp.window.center({{ window = \"{addr}\" }})")),
                WinAct::NextOutput => ("movewindow mon:+1".to_string(), format!("hl.dsp.window.move({{ monitor = \"+1\", window = \"{addr}\" }})")),
            };
            hypr_dispatch(&legacy, &lua)
        }
        Wm::Other => false,
    }
}

/// Runs `script` with sh through the compositor, so it gets the session's environment and lives
/// on after whatever asked; false when there's no compositor to ask.
pub fn spawn_sh(script: &str) -> bool {
    match which() {
        Wm::Niri => niri(json!({ "Action": { "Spawn": { "command": ["sh", "-c", script] } } })).is_some(),
        Wm::Hyprland => hypr_dispatch(&format!("exec {script}"), &format!("hl.dsp.exec_cmd({})", crate::hyprconf::lua_str(script))),
        Wm::Other => false,
    }
}

pub fn quit() -> bool {
    match which() {
        Wm::Niri => niri(json!({ "Action": { "Quit": { "skip_confirmation": true } } })).is_some(),
        Wm::Hyprland => hypr_dispatch("exit", "hl.dsp.exit()"),
        Wm::Other => false,
    }
}

pub fn screens(on: bool) -> bool {
    match which() {
        Wm::Niri => niri(json!({ "Action": if on { json!({ "PowerOnMonitors": {} }) } else { json!({ "PowerOffMonitors": {} }) } })).is_some(),
        Wm::Hyprland => if on { hypr_dispatch("dpms on", "hl.dsp.dpms({ action = \"on\" })") } else { hypr_dispatch("dpms off", "hl.dsp.dpms({ action = \"off\" })") },
        Wm::Other => false,
    }
}

pub fn layouts() -> Option<(Vec<String>, usize)> {
    match which() {
        Wm::Niri => {
            let v = niri(json!("KeyboardLayouts"))?;
            let l = v.get("Ok")?.get("KeyboardLayouts")?;
            let names = l.get("names")?.as_array()?.iter().filter_map(|n| n.as_str().map(str::to_string)).collect();
            Some((names, l.get("current_idx")?.as_u64()? as usize))
        }
        Wm::Hyprland => {
            let v = hypr_json("devices")?;
            let kb = v.get("keyboards")?.as_array()?.iter().find(|k| k.get("main").and_then(Value::as_bool).unwrap_or(false))?.clone();
            let names: Vec<String> = kb.get("layout")?.as_str()?.split(',').map(|s| s.trim().to_string()).collect();
            let active = kb.get("active_keymap")?.as_str()?.to_string();
            let idx = names.iter().position(|n| active.to_lowercase().contains(&n.to_lowercase())).unwrap_or(0);
            Some((names, idx))
        }
        _ => None,
    }
}

#[cfg(test)]
mod minimized_tests {
    use super::*;

    #[test]
    fn the_desktop_is_left_for_the_workspace_it_covered() {
        let step = |space, before: Option<&str>| desktop_step("DP-2", space, before.map(str::to_string));
        assert_eq!(step((3, "3"), None), ("name:digit-desktop-DP-2".into(), Some("3".into())));
        assert_eq!(step((-5, "mail"), None).1, Some("name:mail".into()));
        assert_eq!(step((-4, "digit-desktop-DP-2"), Some("3")), ("3".into(), None));
        assert_eq!(step((-4, "digit-desktop-DP-2"), None), ("1".into(), None));
    }

    #[test]
    fn a_window_coming_to_the_desktop_is_noticed_and_others_are_not() {
        assert_eq!(on_desktop("openwindow", "55d0,digit-desktop-DP-2,foot,a, title"), Some((0x55d0, "DP-2")));
        assert_eq!(on_desktop("movewindowv2", "55d0,-1337,digit-desktop-HDMI-A-1"), Some((0x55d0, "HDMI-A-1")));
        assert_eq!(on_desktop("openwindow", "55d0,2,foot,digit-desktop-DP-2"), None);
        assert_eq!(on_desktop("movewindowv2", "55d0,2,2"), None);
        assert_eq!(on_desktop("openwindow", "55d0,name:digit-desktop-DP-2,foot,a"), Some((0x55d0, "DP-2")));
        assert_eq!(on_desktop("closewindow", "55d0"), None);
    }

    #[test]
    fn the_pointer_is_found_on_scaled_and_turned_outputs() {
        let outputs = [
            serde_json::json!({ "name": "A", "x": 0, "y": 0, "width": 2560, "height": 1440, "scale": 1.25, "transform": 0 }),
            serde_json::json!({ "name": "B", "x": 2048, "y": -200, "width": 1920, "height": 1080, "scale": 1.0, "transform": 1 }),
        ];
        assert_eq!(under(&outputs, 2047.0, 10.0), Some(("A".into(), 2047.0, 10.0)));
        assert_eq!(under(&outputs, 2048.0, 1700.0), Some(("B".into(), 0.0, 1900.0)));
        assert_eq!(under(&outputs, 3200.0, 0.0), None);
        assert_eq!(under(&outputs, 100.0, 1200.0), None);
    }

    #[test]
    fn the_center_floats_and_the_rest_of_the_screen_tiles() {
        let at = |x, y| Zone::at(x, y, 1280.0, 720.0);
        assert_eq!(at(640.0, 504.0), Some(Zone::Float));
        for y in [505.0, 540.0, 580.0, 635.0, 719.0] {
            assert_eq!(at(640.0, y), Some(Zone::Tiled));
        }
        assert_eq!(at(900.0, 360.0), Some(Zone::Tiled));
        assert_eq!([at(640.0, 720.0), at(-1.0, 360.0)], [None, None]);
    }

    #[test]
    fn a_window_is_brought_to_the_workspace_on_top_of_its_screen() {
        let shown = |special: &str, id: i64, name: &str| {
            let m = json!({ "specialWorkspace": { "name": special }, "activeWorkspace": { "id": id, "name": name } });
            hypr_shown_space(&m).and_then(hypr_space_selector)
        };
        assert_eq!(shown("", 3, "3").as_deref(), Some("3"));
        assert_eq!(shown("", -1337, "mail").as_deref(), Some("name:mail"));
        assert_eq!(shown("special:scratchpad", 3, "3").as_deref(), Some("special:scratchpad"));
        assert_eq!(shown("", 0, ""), None);
    }

    #[test]
    fn hypr_work_area_uses_scaled_rotated_dimensions_and_logical_reservations() {
        let mut monitor = serde_json::json!({"scale": 1.25, "width": 2560, "height": 1600, "transform": 0, "reserved": [10, 38, 12, 20]});
        assert_eq!(hypr_work_area(&monitor), Some([10.0, 38.0, 2026.0, 1222.0]));
        monitor["transform"] = 3.into();
        assert_eq!(hypr_work_area(&monitor), Some([10.0, 38.0, 1258.0, 1990.0]));
        monitor["scale"] = 0.into();
        assert_eq!(hypr_work_area(&monitor), None);
    }

    #[test]
    fn only_the_minimized_special_workspace_is_minimized() {
        for (name, expected) in [("special:minimized", true), ("minimized", false), ("special:other", false), ("1", false)] {
            assert_eq!(hypr_minimized(&json!({ "workspace": { "id": -99, "name": name } })), expected);
        }
        assert!(!hypr_minimized(&json!({})));
    }

    #[test]
    fn niris_version_is_told_from_an_earlier_one() {
        assert!(since("26.12 (v26.12)", (26, 12)) && since("27.04", (26, 12)) && since("26.12.1 (abc123)", (26, 12)));
        assert!(!since("26.04 (v26.04)", (26, 12)) && !since("25.11", (26, 12)) && !since("unknown", (26, 12)) && !since("", (26, 12)));
    }

    #[test]
    fn a_maximized_window_is_not_fullscreen() {
        let on = |mode: i64, ws: i64| hypr_fullscreen_on(&json!({ "workspace": { "id": ws }, "fullscreen": mode }), 1);
        assert!(!on(0, 1));
        assert!(!on(1, 1), "maximized");
        assert!(on(2, 1));
        assert!(on(3, 1));
        assert!(!on(2, 4), "fullscreen on another workspace");
    }
}
