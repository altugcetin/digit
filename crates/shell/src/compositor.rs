use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::sync::atomic::Ordering;
use std::time::Duration;

#[derive(Clone, Debug)]
pub struct Window {
    pub id: u64,
    pub title: String,
    pub app_id: String,
    pub focused: bool,
    pub space: u64,
    pub floating: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Space {
    pub id: u64,
    pub idx: u64,
    pub output: String,
    pub active: bool,
    pub focused: bool,
    pub filled: bool,
    /// It's shown with a scratchpad's windows over it.
    pub covered: bool,
    /// It has a tiled window.
    pub tiled: bool,
    /// It has a fullscreen window. Only known on Hyprland.
    pub full: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Running {
    pub minimized: bool,
    pub id: u64,
    pub app_id: String,
    pub focused: bool,
    /// Left out of screen sharing.
    pub private: bool,
    pub stamp: u64,
}

/// The window the menu bar speaks of: the focused one, or the last that was.
pub fn front(list: &[Running]) -> Option<&Running> {
    list.iter().find(|r| r.focused).or_else(|| list.iter().max_by_key(|r| r.stamp))
}

enum Feed {
    Casts(usize),
    Spaces(Vec<Space>),
    Windows(Vec<Running>),
    Opened(Value),
    Changed(Value),
    Layouts(Value),
    /// niri: another window is in focus on a workspace, in front or not.
    Front,
    Keyboard(String),
    // Direct event, independent of whether a window-list snapshot changed.
    /// `opened`: a window that just opened; `focused`: the window focus went to, when known.
    DesktopFocus { opened: Option<u64>, focused: Option<u64> },
}

/// A layout's name without its variant, unless another of `all` would then be called the same.
fn short_layout(name: &str, all: &[String]) -> String {
    fn plain(name: &str) -> &str { name.split(['(', ',']).next().unwrap_or(name).trim() }
    let twin = all.iter().any(|o| o.trim() != name.trim() && plain(o) == plain(name));
    if twin { name.trim() } else { plain(name) }.chars().take(40).collect()
}

fn running_of(w: &Value) -> Option<Running> {
    Some(Running {
        minimized: false,
        id: w.get("id")?.as_u64()?,
        app_id: kit::gamescope::real_id(w.get("app_id").and_then(Value::as_str).unwrap_or_default(), w.get("pid").and_then(Value::as_u64).map(|p| p as u32)),
        focused: w.get("is_focused").and_then(Value::as_bool).unwrap_or(false),
        private: false,
        stamp: w.get("focus_timestamp").and_then(|t| Some(t.get("secs")?.as_u64()? * 1_000_000_000 + t.get("nanos")?.as_u64()?)).unwrap_or(0),
    })
}

fn read_windows(event: &Value, list: &mut Vec<Running>, tick: &mut u64) -> bool {
    let shape = |l: &Vec<Running>| l.iter().map(|r| (r.id, r.app_id.clone(), r.focused, r.minimized)).collect::<Vec<_>>();
    let before = shape(list);
    if let Some(all) = event.get("WindowsChanged").and_then(|e| e.get("windows")).and_then(Value::as_array) {
        *list = all.iter().filter_map(running_of).collect();
    } else if let Some(w) = event.get("WindowOpenedOrChanged").and_then(|e| e.get("window")).and_then(running_of) {
        if w.focused {
            for r in list.iter_mut() {
                r.focused = false;
            }
        }
        match list.iter_mut().find(|r| r.id == w.id) {
            Some(r) => {
                r.app_id = w.app_id;
                r.focused = w.focused;
                r.minimized = w.minimized;
            }
            None => list.push(w),
        }
    } else if let Some(id) = event.get("WindowClosed").and_then(|e| e.get("id")).and_then(Value::as_u64) {
        list.retain(|r| r.id != id);
    } else if let Some(e) = event.get("WindowFocusChanged") {
        let id = e.get("id").and_then(Value::as_u64);
        *tick += 1;
        for r in list.iter_mut() {
            r.focused = Some(r.id) == id;
            if r.focused {
                r.stamp = u64::MAX / 2 + *tick;
            }
        }
    }
    list.sort_by_key(|r| r.id);
    shape(list) != before
}

pub fn request(request: Value) -> Option<Value> {
    niri(request)
}

fn niri(request: Value) -> Option<Value> {
    let path = std::env::var_os("NIRI_SOCKET")?;
    let mut stream = UnixStream::connect(path).ok()?;
    stream.set_read_timeout(Some(Duration::from_millis(500))).ok()?;
    stream.set_write_timeout(Some(Duration::from_millis(500))).ok()?;
    writeln!(stream, "{request}").ok()?;
    let mut line = String::new();
    BufReader::new(stream).read_line(&mut line).ok()?;
    let reply: Value = serde_json::from_str(&line).ok()?;
    reply.get("Ok").cloned()
}

pub fn windows() -> Vec<Window> {
    kit::wm::windows()
        .into_iter()
        .map(|w| Window { id: w.id, title: w.title, app_id: w.app_id, focused: w.focused, space: w.space, floating: w.floating })
        .collect()
}

pub fn niri_running() -> bool {
    kit::wm::which() == kit::wm::Wm::Niri
}

pub fn focus(id: u64) {
    kit::wm::focus(id);
}

/// Keeps the pointer from taking focus away for a second after a keyboard switch.
pub fn hold_focus() {
    kit::wm::hold_pointer_focus(Duration::from_secs(1));
}

// A new selection disconnects the previous waiter, including a switch still
// waiting for the panel to disappear. Events only wake it, IPC verifies focus.
static PANEL: std::sync::Mutex<Option<std::sync::mpsc::SyncSender<()>>> = std::sync::Mutex::new(None);

pub fn cancel_panel_focus() {
    PANEL.lock().unwrap().take();
}

fn focus_changed() {
    if let Some(tx) = PANEL.lock().unwrap().as_ref() {
        let _ = tx.try_send(());
    }
}

/// Hyprland can refuse focus until it sees the keyboard release, then refocus
/// what's under the pointer as the panel goes. Verify once more at the end.
pub fn focus_after_panel(id: u64) {
    let (tx, rx) = std::sync::mpsc::sync_channel(1);
    *PANEL.lock().unwrap() = Some(tx);
    hold_focus();
    watch_focus(&rx, || kit::wm::active_window_id() == Some(id), || focus(id), Duration::from_millis(150));
}

fn watch_focus(rx: &std::sync::mpsc::Receiver<()>, active: impl Fn() -> bool, focus: impl Fn(), span: Duration) {
    use std::sync::mpsc::RecvTimeoutError;
    let until = std::time::Instant::now() + span;
    let mut retry = Duration::from_millis(10);
    loop {
        let correct = active();
        if !correct {
            focus();
        }
        let left = until.saturating_duration_since(std::time::Instant::now());
        if left.is_zero() { return; }
        let wait = if correct { left } else { left.min(retry) };
        if rx.recv_timeout(wait) == Err(RecvTimeoutError::Disconnected) { return; }
        retry = (retry * 2).min(Duration::from_millis(40));
    }
}

/// For a panel that gives up the keyboard but stays until the window has the focus.
pub fn focus_once_free(id: u64) {
    hold_focus();
    for ms in [0, 10, 20, 30, 40, 40] {
        std::thread::sleep(Duration::from_millis(ms));
        focus(id);
        if kit::wm::active_window_id() == Some(id) {
            return;
        }
    }
}

pub fn overview() {
    match kit::wm::which() {
        kit::wm::Wm::Niri => {
            std::thread::spawn(|| niri(json!({ "Action": { "ToggleOverview": {} } })));
        }
        _ => {}
    }
}

pub fn screenshot() {
    let argv: [&std::ffi::OsStr; 1] = ["digit-snap".as_ref()];
    if gtk::gio::Subprocess::newv(&argv, gtk::gio::SubprocessFlags::STDOUT_SILENCE | gtk::gio::SubprocessFlags::STDERR_SILENCE).is_err() {
        std::thread::spawn(|| niri(json!({ "Action": { "Screenshot": { "show_pointer": false } } })));
    }
}

pub fn pick_color() -> Option<[f64; 3]> {
    let path = std::env::var_os("NIRI_SOCKET")?;
    let mut stream = UnixStream::connect(path).ok()?;
    stream.set_read_timeout(Some(Duration::from_secs(120))).ok()?;
    writeln!(stream, "\"PickColor\"").ok()?;
    let mut line = String::new();
    BufReader::new(stream).read_line(&mut line).ok()?;
    let reply: Value = serde_json::from_str(&line).ok()?;
    let rgb = reply.get("Ok")?.get("PickedColor")?.get("rgb")?.as_array()?;
    Some([rgb.first()?.as_f64()?, rgb.get(1)?.as_f64()?, rgb.get(2)?.as_f64()?])
}

pub fn focused_app() -> Option<String> {
    kit::wm::focused_window().map(|w| w.app_id)
}

pub fn focused_id() -> Option<u64> {
    kit::wm::focused_window().map(|w| w.id)
}

pub fn act(action: Value) -> bool {
    niri(json!({ "Action": action })).is_some()
}

pub fn focus_space(id: u64) {
    kit::wm::focus_space(id);
}

pub fn focused_output() -> Option<String> {
    kit::wm::focused_output()
}

fn space_of(w: &Value) -> Option<Space> {
    Some(Space {
        id: w.get("id")?.as_u64()?,
        idx: w.get("idx")?.as_u64()?,
        output: w.get("output").and_then(Value::as_str).unwrap_or_default().to_string(),
        active: w.get("is_active").and_then(Value::as_bool).unwrap_or(false),
        focused: w.get("is_focused").and_then(Value::as_bool).unwrap_or(false),
        filled: w.get("active_window_id").is_some_and(|v| !v.is_null()),
        covered: false,
        tiled: false,
        full: false,
    })
}

/// Whether the workspace shown on the screen `output` is one that `is` holds for.
pub fn shows(spaces: &[Space], output: &str, is: impl Fn(&Space) -> bool) -> bool {
    spaces.iter().any(|s| s.output == output && s.active && is(s))
}

/// Keeps `live`, the casts there are and whether they are on, with niri's events. Those of the
/// process `own` aren't: digit's pictures of windows come as casts too.
fn read_casts(event: &Value, live: &mut std::collections::HashMap<u64, bool>, own: u32) {
    let entry = |c: &Value| {
        let mine = c.get("pid").and_then(Value::as_u64) == Some(own.into());
        if mine { None } else { Some((c.get("stream_id")?.as_u64()?, c.get("is_active").and_then(Value::as_bool).unwrap_or(true))) }
    };
    if let Some(all) = event.get("CastsChanged").and_then(|e| e.get("casts")).and_then(Value::as_array) {
        *live = all.iter().filter_map(entry).collect();
    } else if let Some(cast) = event.get("CastStartedOrChanged").and_then(|e| e.get("cast")) {
        live.extend(entry(cast));
    } else if let Some(id) = event.get("CastStopped").and_then(|e| e.get("stream_id")).and_then(Value::as_u64) {
        live.remove(&id);
    }
}

/// Keeps `tiles`, the workspace of each tiled window by its id, with niri's events.
fn read_tiles(event: &Value, tiles: &mut std::collections::HashMap<u64, u64>) {
    let one = event.get("WindowOpenedOrChanged").and_then(|e| e.get("window"));
    let all = event.get("WindowsChanged").and_then(|e| e.get("windows")).and_then(Value::as_array);
    if let Some(all) = all.map(Vec::as_slice).or(one.map(std::slice::from_ref)) {
        if one.is_none() {
            tiles.clear();
        }
        for w in all {
            let Some(id) = w.get("id").and_then(Value::as_u64) else { continue };
            let floating = w.get("is_floating").and_then(Value::as_bool).unwrap_or(false);
            match w.get("workspace_id").and_then(Value::as_u64).filter(|_| !floating) {
                Some(space) => tiles.insert(id, space),
                None => tiles.remove(&id),
            };
        }
    } else if let Some(id) = event.get("WindowClosed").and_then(|e| e.get("id")).and_then(Value::as_u64) {
        tiles.remove(&id);
    }
}

/// Notes on `spaces` which have tiled windows; whether that changed any.
fn mark_tiled(spaces: &mut [Space], tiles: &std::collections::HashMap<u64, u64>) -> bool {
    let mut changed = false;
    for s in spaces {
        let tiled = tiles.values().any(|on| *on == s.id);
        changed |= std::mem::replace(&mut s.tiled, tiled) != tiled;
    }
    changed
}

fn read_spaces(event: &Value, spaces: &mut Vec<Space>) -> bool {
    let before = spaces.clone();
    if let Some(all) = event.get("WorkspacesChanged").and_then(|e| e.get("workspaces")).and_then(Value::as_array) {
        *spaces = all.iter().filter_map(space_of).collect();
        spaces.sort_by(|a, b| a.output.cmp(&b.output).then(a.idx.cmp(&b.idx)));
    } else if let Some(e) = event.get("WorkspaceActivated") {
        let id = e.get("id").and_then(Value::as_u64).unwrap_or(0);
        let focused = e.get("focused").and_then(Value::as_bool).unwrap_or(false);
        let output = spaces.iter().find(|s| s.id == id).map(|s| s.output.clone());
        for s in spaces.iter_mut() {
            if Some(&s.output) == output.as_ref() {
                s.active = s.id == id;
            }
            if focused {
                s.focused = s.id == id;
            }
        }
    } else if let Some(e) = event.get("WorkspaceActiveWindowChanged") {
        let id = e.get("workspace_id").and_then(Value::as_u64).unwrap_or(0);
        let filled = e.get("active_window_id").is_some_and(|v| !v.is_null());
        if let Some(s) = spaces.iter_mut().find(|s| s.id == id) {
            s.filled = filled;
        }
    }
    *spaces != before
}

fn events(tx: async_channel::Sender<Feed>) {
    crate::winshot::able();
    let mut wait = 1;
    loop {
        if let Some(mut stream) = std::env::var_os("NIRI_SOCKET").and_then(|p| UnixStream::connect(p).ok()) {
            if writeln!(stream, "\"EventStream\"").is_ok() {
                wait = 1;
                let mut reader = BufReader::new(stream);
                let mut line = String::new();
                let mut live: std::collections::HashMap<u64, bool> = std::collections::HashMap::new();
                let mut spaces: Vec<Space> = Vec::new();
                let mut windows: Vec<Running> = Vec::new();
                let mut tiles = std::collections::HashMap::new();
                let mut tick = 0u64;
                let mut sent = usize::MAX;
                let mut keyboard: (Vec<String>, Option<u64>) = (Vec::new(), None);
                while reader.read_line(&mut line).is_ok_and(|n| n > 0) {
                    if line.starts_with("{\"KeyboardLayout") {
                        if let Ok(event) = serde_json::from_str::<Value>(&line) {
                            if let Some(l) = event.get("KeyboardLayoutsChanged").and_then(|e| e.get("keyboard_layouts")) {
                                keyboard.0 = l.get("names").and_then(Value::as_array).map(|a| a.iter().filter_map(|n| n.as_str().map(str::to_string)).collect()).unwrap_or_default();
                                keyboard.1 = l.get("current_idx").and_then(Value::as_u64);
                            } else if let Some(idx) = event.get("KeyboardLayoutSwitched").and_then(|e| e.get("idx")).and_then(Value::as_u64) {
                                let changed = keyboard.1.is_some_and(|old| old != idx);
                                keyboard.1 = Some(idx);
                                if let Some(name) = keyboard.0.get(idx as usize).filter(|_| changed && keyboard.0.len() > 1) {
                                    if tx.send_blocking(Feed::Keyboard(short_layout(name, &keyboard.0))).is_err() {
                                        return;
                                    }
                                }
                            }
                        }
                        line.clear();
                        continue;
                    }
                    if line.starts_with("{\"Cast") {
                        if let Ok(event) = serde_json::from_str::<Value>(&line) {
                            read_casts(&event, &mut live, std::process::id());
                            let n = live.values().filter(|a| **a).count();
                            if n != sent {
                                sent = n;
                                if tx.send_blocking(Feed::Casts(n)).is_err() {
                                    return;
                                }
                            }
                        }
                    } else if line.starts_with("{\"Window") {
                        if let Ok(event) = serde_json::from_str::<Value>(&line) {
                            if event.get("WindowFocusChanged").is_some() { focus_changed(); }
                            let focused = niri_focused(&event);
                            if niri_desktop_focus(&event, &windows) && tx.send_blocking(Feed::DesktopFocus { opened: None, focused }).is_err() {
                                return;
                            }
                            if let Some(w) = event.get("WindowOpenedOrChanged").and_then(|e| e.get("window")) {
                                let id = w.get("id").and_then(Value::as_u64);
                                let fresh = !windows.is_empty() && id.is_some_and(|id| !windows.iter().any(|r| r.id == id));
                                let feed = if fresh { Feed::Opened(w.clone()) } else { Feed::Changed(w.clone()) };
                                if tx.send_blocking(feed).is_err() {
                                    return;
                                }
                            } else if let Some(changes) = event.get("WindowLayoutsChanged").and_then(|e| e.get("changes")) {
                                if tx.send_blocking(Feed::Layouts(changes.clone())).is_err() {
                                    return;
                                }
                            }
                            if read_windows(&event, &mut windows, &mut tick) && tx.send_blocking(Feed::Windows(windows.clone())).is_err() {
                                return;
                            }
                            read_tiles(&event, &mut tiles);
                            if mark_tiled(&mut spaces, &tiles) && tx.send_blocking(Feed::Spaces(spaces.clone())).is_err() {
                                return;
                            }
                        }
                    } else if line.starts_with("{\"Workspace") {
                        if let Ok(event) = serde_json::from_str::<Value>(&line) {
                            if event.get("WorkspaceActiveWindowChanged").is_some() && tx.send_blocking(Feed::Front).is_err() {
                                return;
                            }
                            let changed = read_spaces(&event, &mut spaces);
                            if (mark_tiled(&mut spaces, &tiles) || changed) && tx.send_blocking(Feed::Spaces(spaces.clone())).is_err() {
                                return;
                            }
                        }
                    }
                    line.clear();
                }
                if sent > 0 && sent != usize::MAX && tx.send_blocking(Feed::Casts(0)).is_err() {
                    return;
                }
            }
        }
        if tx.is_closed() {
            return;
        }
        std::thread::sleep(Duration::from_secs(wait));
        wait = (wait * 2).min(30);
    }
}

fn running_list(windows: &[kit::wm::Win]) -> Vec<Running> {
    let mut list: Vec<Running> = windows.iter().map(|w| Running { minimized: w.minimized, id: w.id, app_id: w.app_id.clone(), focused: w.focused, private: w.private, stamp: w.stamp }).collect();
    list.sort_by_key(|r| r.id);
    list
}

pub(crate) fn space_list(windows: &[kit::wm::Win]) -> Vec<Space> {
    let has = |id: u64, is: fn(&kit::wm::Win) -> bool| windows.iter().any(|w| w.space == id && is(w));
    kit::wm::workspaces().into_iter().map(|w| Space { tiled: has(w.id, |w| !w.floating), full: has(w.id, |w| w.fullscreen), id: w.id, idx: w.idx, output: w.output, active: w.active, focused: w.focused, filled: w.filled, covered: w.covered }).collect()
}

fn snapshot(tx: &async_channel::Sender<Feed>, last: &mut (Vec<Running>, Vec<Space>)) -> bool {
    let all = kit::wm::windows();
    let (windows, spaces) = (running_list(&all), space_list(&all));
    if windows != last.0 {
        last.0 = windows.clone();
        if tx.send_blocking(Feed::Windows(windows)).is_err() {
            return false;
        }
    }
    if spaces != last.1 {
        last.1 = spaces.clone();
        if tx.send_blocking(Feed::Spaces(spaces)).is_err() {
            return false;
        }
    }
    true
}

/// How long what Hyprland tells of digit's own pictures is taken as told once.
const ASKED: Duration = Duration::from_secs(2);

/// Screenshot and colour picker tools read the screen through the same capture path; that is not screen sharing.
const CAPTURE_TOOLS: [&str; 6] = ["digit-snap", "grim", "hyprpicker", "hyprshot", "wayfreeze", "flameshot"];

fn capture_tool_running() -> bool {
    let Ok(procs) = std::fs::read_dir("/proc") else { return false };
    procs.flatten().any(|p| std::fs::read_to_string(p.path().join("comm")).is_ok_and(|c| CAPTURE_TOOLS.contains(&c.trim())))
}

fn hypr_layout(data: &str, all: impl FnOnce() -> Vec<String>) -> Option<String> {
    let (device, name) = data.split_once(',').unwrap_or(("", data));
    // Menu shortcuts create a temporary keyboard that announces its own keymap.
    if device == "hl-virtual-keyboard-wtype" {
        return None;
    }
    (!name.is_empty() && !name.eq_ignore_ascii_case("none") && !name.eq_ignore_ascii_case("error")).then(|| short_layout(name, &all()))
}

/// A window opened or focused, as `(opened, focused)`: Hyprland sends each focus change twice,
/// and only `activewindowv2` names the window.
fn hypr_desktop_focus(event: &str, data: &str) -> Option<(Option<u64>, Option<u64>)> {
    let address = |text: &str| u64::from_str_radix(text.trim().trim_start_matches("0x"), 16).ok();
    match event {
        "openwindow" => Some((address(data.split(',').next()?), None)),
        // Empty activewindow means focus was cleared (including focusing a layer).
        "activewindowv2" if !data.trim_matches(',').is_empty() => Some((None, address(data))),
        _ => None,
    }
}
/// The window a niri event says focus went to: a window opened or changed only counts focused.
fn niri_focused(event: &Value) -> Option<u64> {
    let window = event.get("WindowOpenedOrChanged").and_then(|e| e.get("window")).filter(|w| w.get("is_focused").and_then(Value::as_bool) == Some(true));
    event.get("WindowFocusChanged").or(window).and_then(|e| e.get("id")).and_then(Value::as_u64)
}

fn niri_desktop_focus(event: &Value, windows: &[Running]) -> bool {
    if event.get("WindowFocusChanged").and_then(|e| e.get("id")).and_then(Value::as_u64).is_some() {
        return true;
    }
    event.get("WindowOpenedOrChanged").and_then(|e| e.get("window")).is_some_and(|w| {
        let previous = w.get("id").and_then(Value::as_u64).and_then(|id| windows.iter().find(|r| r.id == id));
        previous.is_none() || (w.get("is_focused").and_then(Value::as_bool) == Some(true) && previous.is_some_and(|w| !w.focused))
    })
}

/// Whether a rule hides windows from sharing by their title, which can change at any time.
fn hides_by_title() -> bool {
    kit::winrules::read(&kit::prefs::read()).iter().any(|r| r.no_share && !r.title.trim().is_empty())
}

fn hypr_events(tx: async_channel::Sender<Feed>) {
    let mut wait = 1;
    loop {
        if let Some(stream) = kit::wm::hypr_dir().and_then(|d| UnixStream::connect(d.join(".socket2.sock")).ok()) {
            wait = 1;
            let mut last = (Vec::new(), Vec::new());
            let mut titles = hides_by_title();
            let mut asked: Option<std::time::Instant> = None;
            let again = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
            if !snapshot(&tx, &mut last) {
                return;
            }
            // The events only tell of changes: a share that's on already is asked for.
            let casts = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(usize::from(crate::privacy::shared())));
            if casts.load(Ordering::Relaxed) > 0 && tx.send_blocking(Feed::Casts(1)).is_err() {
                return;
            }
            for line in BufReader::new(stream).lines() {
                let Ok(line) = line else { break };
                let (event, data) = line.split_once(">>").unwrap_or((line.as_str(), ""));
                if event == "activewindowv2" { focus_changed(); }
                kit::wm::leave_desktop(event, data);
                if let Some((opened, focused)) = hypr_desktop_focus(event, data)
                    && tx.send_blocking(Feed::DesktopFocus { opened, focused }).is_err() {
                    return;
                }
                if event == "configreloaded" {
                    titles = hides_by_title();
                }
                match event {
                    "windowtitlev2" if !titles => {}
                    "activelayout" => {
                        if let Some(name) = hypr_layout(data, kit::xkb::names)
                            && tx.send_blocking(Feed::Keyboard(name)).is_err() {
                            return;
                        }
                    }
                    "screencast" => {
                        // Digit's own pictures of windows come as sharing too, many at a time.
                        let own = crate::winshot::busy() && data.ends_with(",window");
                        if own && asked.is_some_and(|at| at.elapsed() < ASKED) {
                            // Something else may have begun to share among them: looked at again
                            // once they're over.
                            if !again.swap(true, Ordering::Relaxed) {
                                let (tx, again, casts) = (tx.clone(), again.clone(), casts.clone());
                                std::thread::spawn(move || {
                                    std::thread::sleep(ASKED);
                                    again.store(false, Ordering::Relaxed);
                                    let n = usize::from(crate::privacy::shared());
                                    if casts.swap(n, Ordering::Relaxed) != n {
                                        let _ = tx.send_blocking(Feed::Casts(n));
                                    }
                                });
                            }
                            continue;
                        }
                        let n = usize::from(if own {
                            asked = Some(std::time::Instant::now());
                            crate::privacy::shared()
                        } else {
                            data.starts_with('1')
                        });
                        if n > casts.load(Ordering::Relaxed) && capture_tool_running() {
                            continue;
                        }
                        if casts.swap(n, Ordering::Relaxed) != n && tx.send_blocking(Feed::Casts(n)).is_err() {
                            return;
                        }
                    }
                    "workspace" | "workspacev2" | "focusedmon" | "focusedmonv2" | "activewindowv2" | "openwindow" | "closewindow" | "movewindow" | "movewindowv2" | "createworkspacev2" | "destroyworkspacev2" | "moveworkspacev2" | "monitoradded" | "monitorremoved" | "changefloatingmode" | "fullscreen" | "activespecial" | "configreloaded" | "windowtitlev2" => {
                        if !snapshot(&tx, &mut last) {
                            return;
                        }
                    }
                    _ => {}
                }
            }
        }
        if tx.is_closed() {
            return;
        }
        std::thread::sleep(Duration::from_secs(wait));
        wait = (wait * 2).min(30);
    }
}

pub fn watch(app: &std::rc::Rc<crate::app::App>) {
    let (tx, rx) = async_channel::bounded::<Feed>(16);
    match kit::wm::which() {
        kit::wm::Wm::Niri => {
            let _ = std::thread::Builder::new().name("digit-niri".into()).stack_size(128 * 1024).spawn(move || events(tx));
        }
        kit::wm::Wm::Hyprland => {
            let _ = std::thread::Builder::new().name("digit-hypr".into()).stack_size(128 * 1024).spawn(move || hypr_events(tx));
        }
        kit::wm::Wm::Other => return,
    }
    let weak = std::rc::Rc::downgrade(app);
    let quiet = std::rc::Rc::new(std::cell::Cell::new(0u64));
    let live = std::rc::Rc::new(std::cell::Cell::new(false));
    let starts = std::rc::Rc::new(std::cell::Cell::new(0u32));
    let pending = std::rc::Rc::new(std::cell::Cell::new(false));
    gtk::glib::spawn_future_local(async move {
        while let Ok(feed) = rx.recv().await {
            let Some(app) = weak.upgrade() else { break };
            match feed {
                // digit's own recorder shows as recording, not as someone sharing the screen. Only what
                // it gets through the portal is a cast.
                Feed::Casts(n) if n > 0 && crate::gsr::casting() => {}
                // A screenshot is a cast that starts and stops within a moment; only a cast that is
                // still on (or starts again) a second later counts as sharing the screen.
                Feed::Casts(n) if n > 0 => {
                    quiet.set(quiet.get() + 1);
                    live.set(true);
                    starts.set(starts.get() + 1);
                    if app.lights.borrow().screen == 0 && !pending.replace(true) {
                        let (later, live, starts, pending) = (std::rc::Rc::downgrade(&app), live.clone(), starts.clone(), pending.clone());
                        gtk::glib::timeout_add_local_once(Duration::from_millis(1000), move || {
                            pending.set(false);
                            let real = live.get() || starts.get() >= 2;
                            starts.set(0);
                            if let (true, Some(app)) = (real, later.upgrade()) {
                                app.set_lights(|l| l.screen = n);
                            }
                        });
                    }
                }
                Feed::Casts(_) => {
                    live.set(false);
                    let generation = quiet.get() + 1;
                    quiet.set(generation);
                    let (later, quiet) = (std::rc::Rc::downgrade(&app), quiet.clone());
                    gtk::glib::timeout_add_local_once(Duration::from_secs(3), move || {
                        if quiet.get() != generation {
                            return;
                        }
                        if let Some(app) = later.upgrade() {
                            app.set_lights(|l| l.screen = 0);
                        }
                    });
                }
                Feed::Spaces(spaces) => app.set_spaces(spaces),
                Feed::Windows(list) => {
                    crate::free::retain(list.iter().map(|w| w.id));
                    app.set_running(list);
                }
                Feed::Opened(w) => crate::free::opened(&app, w),
                Feed::Changed(w) => crate::free::changed(&app, w),
                Feed::Layouts(c) => {
                    crate::free::layouts(&app, c);
                    crate::overview::changed();
                }
                Feed::Front => crate::overview::changed(),
                Feed::Keyboard(name) => app.request(crate::app::Peek::Osd { icon: "keyboard", text: name, level: None }),
                Feed::DesktopFocus { opened, focused } => crate::deskicons::window_focus(opened, focused),
            }
        }
    });
}

#[cfg(test)]
mod compositor_tests {
    use super::*;

    #[test]
    fn niri_a_workspace_is_tiled_while_a_window_on_it_is() {
        let window = |id: u64, space: u64, floating: bool| json!({"id": id, "workspace_id": space, "is_floating": floating});
        let (mut spaces, mut tiles) = (Vec::new(), std::collections::HashMap::new());
        read_spaces(&json!({"WorkspacesChanged": {"workspaces": [{"id": 1, "idx": 1, "output": "A", "is_active": true}, {"id": 2, "idx": 2, "output": "A"}]}}), &mut spaces);
        let mut on = |event: Value| {
            read_tiles(&event, &mut tiles);
            mark_tiled(&mut spaces, &tiles);
            shows(&spaces, "A", |s| s.tiled)
        };
        assert!(!on(json!({"WindowsChanged": {"windows": [window(7, 1, true), window(8, 2, false)]}})), "it floats, or is elsewhere");
        assert!(on(json!({"WindowOpenedOrChanged": {"window": window(7, 1, false)}})));
        assert!(!on(json!({"WindowOpenedOrChanged": {"window": window(7, 2, false)}})));
        assert!(on(json!({"WindowOpenedOrChanged": {"window": window(9, 1, false)}})));
        assert!(!on(json!({"WindowClosed": {"id": 9}})));
    }

    #[test]
    fn hypr_layout_ignores_menu_keymaps_and_missing_layouts() {
        assert_eq!(hypr_layout("hl-virtual-keyboard-wtype,English (US)", Vec::new), None);
        assert_eq!(hypr_layout("hl-virtual-keyboard-wtype,none", Vec::new), None);
        assert_eq!(hypr_layout("kbd,error", Vec::new), None);
        assert_eq!(hypr_layout("kbd,Turkish (F)", Vec::new).as_deref(), Some("Turkish"));
        let all = || ["English (US)", "Turkish", "Turkish (F)"].map(String::from).to_vec();
        for (name, said) in [("Turkish (F)", "Turkish (F)"), ("Turkish", "Turkish"), ("English (US)", "English")] {
            assert_eq!(hypr_layout(&format!("kbd,{name}"), all).as_deref(), Some(said));
        }
    }

    #[test]
    fn stable_focus_is_checked_only_at_panel_release_and_afterwards() {
        let (_tx, rx) = std::sync::mpsc::sync_channel(1);
        let calls = std::cell::Cell::new(0);
        watch_focus(&rx, || { calls.set(calls.get() + 1); true }, || panic!("already focused"), Duration::from_millis(5));
        assert_eq!(calls.get(), 2);
    }

    #[test]
    fn a_focus_event_can_restore_the_pick_and_a_new_selection_cancels_the_wait() {
        let (tx, rx) = std::sync::mpsc::sync_channel(1);
        tx.send(()).unwrap();
        let tx = std::cell::RefCell::new(Some(tx));
        let first = std::cell::Cell::new(true);
        watch_focus(&rx, || first.replace(false), || { assert!(tx.borrow_mut().take().is_some()); }, Duration::from_secs(1));
        assert!(tx.borrow().is_none());
    }

    #[test]
    fn hypr_open_keeps_exact_address_and_focus_events_release_without_nudges() {
        assert_eq!(hypr_desktop_focus("openwindow", "abc123,1,app,title,with,commas"), Some((Some(0xabc123), None)));
        assert_eq!(hypr_desktop_focus("activewindow", "app,title"), None, "the same change comes again as activewindowv2");
        assert_eq!(hypr_desktop_focus("activewindowv2", "abc123"), Some((None, Some(0xabc123))));
        assert_eq!(hypr_desktop_focus("activewindow", ","), None);
        assert_eq!(hypr_desktop_focus("activewindowv2", ""), None);
        assert_eq!(hypr_desktop_focus("closewindow", "abc123"), None);
    }

    #[test]
    fn niri_first_window_open_and_repeated_focus_release_but_title_changes_do_not() {
        let opened = json!({"WindowOpenedOrChanged": {"window": {"id": 9, "is_focused": false}}});
        assert!(niri_desktop_focus(&opened, &[]));
        let running = vec![Running { minimized: false, id: 9, app_id: "app".into(), focused: false, private: false, stamp: 0 }];
        assert!(!niri_desktop_focus(&opened, &running));
        assert!(niri_desktop_focus(&json!({"WindowFocusChanged": {"id": 9}}), &running));
        assert!(!niri_desktop_focus(&json!({"WindowFocusChanged": {"id": null}}), &running));
        assert!(niri_desktop_focus(&json!({"WindowOpenedOrChanged": {"window": {"id": 9, "is_focused": true}}}), &running));
    }

    #[test]
    fn niri_digits_own_pictures_of_windows_are_not_sharing() {
        let mut live = std::collections::HashMap::new();
        let cast = |id: u64, pid: Value| json!({ "stream_id": id, "pid": pid, "is_active": true });
        read_casts(&json!({"CastsChanged": {"casts": [cast(1, json!(42)), cast(2, json!(7)), cast(3, Value::Null)]}}), &mut live, 42);
        assert!(live.len() == 2 && !live.contains_key(&1));
        read_casts(&json!({"CastStartedOrChanged": {"cast": cast(4, json!(42))}}), &mut live, 42);
        read_casts(&json!({"CastStopped": {"stream_id": 4}}), &mut live, 42);
        read_casts(&json!({"CastStopped": {"stream_id": 2}}), &mut live, 42);
        read_casts(&json!({"CastStartedOrChanged": {"cast": cast(5, json!(7))}}), &mut live, 42);
        assert!(live.len() == 2 && live.contains_key(&3) && live.contains_key(&5));
    }

    #[test]
    fn niri_a_window_opened_in_the_background_is_not_where_focus_went() {
        assert_eq!(niri_focused(&json!({"WindowOpenedOrChanged": {"window": {"id": 9, "is_focused": false}}})), None);
        assert_eq!(niri_focused(&json!({"WindowOpenedOrChanged": {"window": {"id": 9, "is_focused": true}}})), Some(9));
        assert_eq!(niri_focused(&json!({"WindowFocusChanged": {"id": 4}})), Some(4));
        assert_eq!(niri_focused(&json!({"WindowFocusChanged": {"id": null}})), None);
    }
}
