//! What is being downloaded, for the dock's Downloads icon. Browsers with KDE's "Plasma
//! Integration" extension report size, speed and the end of each download over D-Bus
//! (org.kde.JobViewServer), as they do on Plasma. For the others, unfinished files in the
//! Downloads folder show how much has arrived. No browser's own files are read, and nothing
//! here is saved, logged or sent.

use gtk::{gio, glib, prelude::*};
pub use kit::downloads::folder;
use kit::downloads::{final_name, unfinished};
use std::cell::RefCell;
use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::time::Duration;

const SERVER: &str = "org.kde.JobViewServer";
const XML: &str = r#"<node>
<interface name="org.kde.JobViewServerV2"><method name="requestView">
<arg name="desktopEntry" type="s" direction="in"/><arg name="capabilities" type="i" direction="in"/>
<arg name="hints" type="a{sv}" direction="in"/><arg name="path" type="o" direction="out"/></method></interface>
<interface name="org.kde.JobViewV3">
<method name="terminate"><arg name="code" type="u" direction="in"/><arg name="message" type="s" direction="in"/><arg name="hints" type="a{sv}" direction="in"/></method>
<method name="update"><arg name="properties" type="a{sv}" direction="in"/></method>
<signal name="cancelRequested"/><signal name="suspendRequested"/><signal name="resumeRequested"/></interface>
</node>"#;

const SECOND: i64 = 1_000_000;
/// Without a byte for this long, a download is waiting.
const STALL: i64 = 10 * SECOND;
/// Without a byte for this long, an unfinished file was left behind.
const LEFT: i64 = 300 * SECOND;
/// How long a new unfinished file waits for its browser to report it, before it shows by itself.
const SETTLE: i64 = 2 * SECOND;
/// Only a download that shows this soon after it began is told as new.
const NEW: i64 = 5 * SECOND;
/// How many downloads that ended are remembered.
const PAST: usize = 100;
/// What a job says it can do (KJob's capabilities).
const KILLABLE: i32 = 1;
const SUSPENDABLE: i32 = 2;

#[derive(Clone, Debug, PartialEq)]
pub struct Running {
    pub id: u64,
    pub name: String,
    pub done: u64,
    pub total: Option<u64>,
    /// Bytes a second.
    pub speed: u64,
    pub waiting: bool,
    pub paused: bool,
    /// Whether its browser lets it be paused, and cancelled.
    pub can: (bool, bool),
}

impl Running {
    pub fn share(&self) -> Option<f64> {
        self.total.map(|t| (self.done as f64 / t as f64).clamp(0.0, 1.0))
    }

    /// "62%", or how much has arrived when the size isn't known.
    pub fn short(&self) -> String {
        self.share().map_or_else(|| glib::format_size(self.done).to_string(), |p| format!("{}%", (p * 100.0) as u32))
    }
}

/// A download that ended, and where it is when it finished rather than being cancelled.
#[derive(Clone, Debug, PartialEq)]
pub struct Ended {
    pub id: u64,
    pub path: Option<PathBuf>,
}

/// A download that's over, for the Download Center. Only in memory.
#[derive(Clone, Debug, PartialEq)]
struct Past {
    id: u64,
    name: String,
    /// Where it is, unless it was cancelled.
    path: Option<PathBuf>,
    size: u64,
    /// Seconds since 1970.
    at: i64,
}

/// Adds what `ended` to `past`, the newest first. `shown` is how they were before.
fn remember(past: &mut VecDeque<Past>, shown: &[Running], ended: &[Ended], at: i64) {
    for e in ended {
        let was = shown.iter().find(|r| r.id == e.id);
        let name = e.path.as_ref().and_then(|p| p.file_name()).map(|n| n.to_string_lossy().into_owned()).or_else(|| was.map(|r| r.name.clone()));
        // Cancelled before anything of it showed.
        let Some(name) = name else { continue };
        past.push_front(Past { id: e.id, name, path: e.path.clone(), size: was.map_or(0, |r| if e.path.is_some() { r.total.unwrap_or(r.done) } else { r.done }), at });
    }
    past.truncate(PAST);
}

fn left(seconds: u64) -> String {
    match seconds {
        0..=59 => format!("{} s left", seconds.max(1)),
        60..=3569 => format!("{} min left", (seconds + 30) / 60),
        _ => format!("{} h left", (seconds + 1800) / 3600),
    }
}

/// One line for all of `list`: "62% · 4.1 MB/s · 2 min left".
pub fn status(list: &[Running]) -> String {
    let mut parts = Vec::new();
    if list.len() > 1 {
        parts.push(format!("{} downloads", list.len()));
    }
    let (done, speed) = list.iter().fold((0, 0), |(d, s), r| (d + r.done, s + r.speed));
    let total = total(list);
    parts.push(total.map_or_else(|| glib::format_size(done).to_string(), |t| format!("{}%", (done as f64 / t as f64 * 100.0).min(100.0) as u32)));
    if list.iter().all(|r| r.paused) {
        parts.push("Paused".into());
    } else if list.iter().all(|r| r.waiting || r.paused) {
        parts.push("Waiting".into());
    } else if speed > 0 {
        parts.push(format!("{}/s", glib::format_size(speed)));
        if let Some(t) = total.filter(|_| list.len() == 1) {
            parts.push(left(t.saturating_sub(done) / speed));
        }
    }
    parts.join(" · ")
}

fn total(list: &[Running]) -> Option<u64> {
    list.iter().map(|r| r.total).sum::<Option<u64>>().filter(|t| *t > 0)
}

/// How far all of `list` is together, when every size is known.
pub fn share(list: &[Running]) -> Option<f64> {
    total(list).map(|t| (list.iter().map(|r| r.done).sum::<u64>() as f64 / t as f64).clamp(0.0, 1.0))
}

/// A download a browser reports.
struct Job {
    id: u64,
    sender: String,
    dest: Option<PathBuf>,
    done: u64,
    total: Option<u64>,
    speed: u64,
    paused: bool,
    /// When bytes last came.
    moved: i64,
    began: i64,
    capable: i32,
    /// Told as new, or too old for it.
    told: bool,
}

/// An unfinished file in the folder.
struct Partial {
    id: u64,
    name: String,
    size: u64,
    speed: f64,
    seen: i64,
    at: i64,
    moved: i64,
    /// Whether it has grown since it was first seen, and isn't just a leftover.
    grows: bool,
    /// A browser reports it, so it doesn't show a second time.
    claimed: bool,
    /// Told as new, or too old for it.
    told: bool,
}

#[derive(Default)]
struct Track {
    folder: PathBuf,
    /// When following began. What was already under way then isn't new.
    since: i64,
    next: u64,
    jobs: HashMap<String, Job>,
    files: HashMap<PathBuf, Partial>,
}

impl Track {
    fn id(&mut self) -> u64 {
        self.next += 1;
        self.next
    }

    fn begin(&mut self, sender: &str, capable: i32, now: i64) -> String {
        let id = self.id();
        let path = format!("/org/digit/jobs/{id}");
        self.jobs.insert(path.clone(), Job { id, sender: sender.into(), dest: None, done: 0, total: None, speed: 0, paused: false, moved: now, began: now, capable, told: now - self.since < NEW });
        path
    }

    /// Only the app that began a job may change it.
    fn job(&mut self, path: &str, sender: &str) -> Option<&mut Job> {
        self.jobs.get_mut(path).filter(|j| j.sender == sender)
    }

    fn update(&mut self, path: &str, sender: &str, p: &glib::VariantDict, now: i64) {
        let Some(j) = self.job(path, sender) else { return };
        let number = |key: &str| p.lookup::<u64>(key).ok().flatten();
        if let Some(dest) = p.lookup::<String>("descriptionValue2").ok().flatten().filter(|d| d.starts_with('/')) {
            j.dest = Some(dest.into());
        }
        if let Some(t) = number("totalBytes") {
            j.total = Some(t).filter(|t| *t > 0);
        }
        if let Some(done) = number("processedBytes") {
            if done != j.done {
                j.moved = now;
            }
            j.done = done;
        }
        if let Some(speed) = number("speed") {
            j.speed = speed;
        }
        if let Some(paused) = p.lookup::<bool>("suspended").ok().flatten() {
            j.paused = paused;
            j.moved = now;
        }
    }

    fn here(&self, j: &Job) -> bool {
        j.dest.as_ref().is_some_and(|d| d.starts_with(&self.folder))
    }

    fn end(&mut self, path: &str, sender: &str, code: u32) -> Option<Ended> {
        self.job(path, sender)?;
        let j = self.jobs.remove(path)?;
        self.here(&j).then(|| Ended { id: j.id, path: j.dest.filter(|_| code == 0) })
    }

    /// The app that reported them is gone. Their files show by themselves if they still grow.
    fn gone(&mut self, sender: &str) -> Vec<Ended> {
        let paths: Vec<String> = self.jobs.iter().filter(|(_, j)| j.sender == sender).map(|(p, _)| p.clone()).collect();
        self.files.values_mut().filter(|f| f.claimed).for_each(|f| (f.claimed, f.grows) = (false, false));
        let ended = paths.iter().filter_map(|p| self.end(p, sender, 1)).collect();
        self.claim();
        ended
    }

    /// Pairs unfinished files with the jobs that write them: by name, then by the closest size,
    /// as Chrome's "Unconfirmed 1234.crdownload" doesn't tell.
    fn claim(&mut self) {
        let mut jobs: Vec<(PathBuf, u64)> = self.jobs.values().filter(|j| self.here(j)).filter_map(|j| Some((j.dest.clone()?, j.done))).collect();
        let named = |dest: &Path| PathBuf::from(format!("{}.crdownload", dest.display()));
        jobs.retain(|(dest, _)| match self.files.get_mut(&named(dest)) {
            Some(f) => {
                (f.claimed, f.told) = (true, true);
                false
            }
            None => true,
        });
        let mut loose: Vec<&mut Partial> = self.files.iter_mut().filter(|(p, _)| p.extension().is_some_and(|e| e == "crdownload")).map(|(_, f)| f).collect();
        // Those already paired keep their place, one for each job.
        let held = loose.iter().filter(|f| f.claimed && f.name == "Download").count().min(jobs.len());
        loose.retain(|f| !f.claimed);
        for (_, done) in jobs.into_iter().skip(held) {
            let Some(k) = (0..loose.len()).min_by_key(|k| loose[*k].size.abs_diff(done)) else { break };
            let f = loose.remove(k);
            (f.claimed, f.told) = (true, true);
        }
    }

    /// Takes in the unfinished files there are now. Those that are gone were cancelled, as a
    /// finished one is renamed.
    fn scan(&mut self, found: Vec<(PathBuf, String, u64)>, now: i64) -> Vec<Ended> {
        let mut ended = Vec::new();
        self.files.retain(|path, f| {
            let there = found.iter().any(|(p, ..)| p == path);
            if !there && shows(f, now) {
                ended.push(Ended { id: f.id, path: None });
            }
            there
        });
        for (path, name, size) in found {
            if let Some(f) = self.files.get_mut(&path) {
                let dt = (now - f.at).max(1) as f64 / SECOND as f64;
                if size > f.size {
                    let speed = (size - f.size) as f64 / dt;
                    f.speed = if f.grows && f.speed > 0.0 { f.speed * 0.7 + speed * 0.3 } else { speed };
                    f.moved = now;
                    f.grows = true;
                }
                f.size = size;
                f.at = now;
            } else {
                let id = self.id();
                self.files.insert(path, Partial { id, name, size, speed: 0.0, seen: now, at: now, moved: now, grows: false, claimed: false, told: now - self.since < NEW });
            }
        }
        self.claim();
        ended
    }

    /// `from` was renamed to `to`: still unfinished under another name, or finished.
    fn renamed(&mut self, from: &Path, to: &Path) -> Option<Ended> {
        let mut f = self.files.remove(from)?;
        if unfinished(to) {
            f.name = final_name(to, |_| false);
            self.files.insert(to.into(), f);
            return None;
        }
        (f.grows && !f.claimed).then(|| Ended { id: f.id, path: (to.parent() == from.parent()).then(|| to.into()) })
    }

    fn running(&self, now: i64) -> Vec<Running> {
        let mut out: Vec<Running> = self.jobs.values().filter(|j| self.here(j)).map(|j| {
            let waiting = now - j.moved > STALL;
            let name = j.dest.as_ref().and_then(|d| d.file_name()).unwrap_or_default().to_string_lossy().into_owned();
            Running { id: j.id, name, done: j.done, total: j.total.filter(|t| *t >= j.done), speed: if waiting || j.paused { 0 } else { j.speed }, waiting, paused: j.paused, can: (j.capable & SUSPENDABLE != 0, j.capable & KILLABLE != 0) }
        }).collect();
        out.extend(self.files.values().filter(|f| shows(f, now)).map(|f| {
            let waiting = now - f.moved > STALL;
            Running { id: f.id, name: f.name.clone(), done: f.size, total: None, speed: if waiting { 0 } else { f.speed as u64 }, waiting, paused: false, can: (false, false) }
        }));
        out.sort_by_key(|r| std::cmp::Reverse(r.id));
        out
    }

    /// The names of downloads that began since the last call.
    fn started(&mut self, now: i64) -> Vec<String> {
        let mut new = Vec::new();
        let folder = &self.folder;
        for j in self.jobs.values_mut().filter(|j| !j.told) {
            let Some(name) = j.dest.as_ref().filter(|d| d.starts_with(folder)).and_then(|d| d.file_name()) else { continue };
            j.told = true;
            if now - j.began < NEW {
                new.push((j.id, name.to_string_lossy().into_owned()));
            }
        }
        for f in self.files.values_mut().filter(|f| !f.told && shows(f, now)) {
            f.told = true;
            if now - f.seen < NEW {
                new.push((f.id, f.name.clone()));
            }
        }
        new.sort();
        new.into_iter().map(|(_, name)| name).collect()
    }

    /// The job shown as `id`, who reports it and the signal to send for `verb`, when it allows that.
    fn asked(&self, id: u64, verb: &str) -> Option<(String, String, &'static str)> {
        let (path, j) = self.jobs.iter().find(|(_, j)| j.id == id && self.here(j))?;
        let (signal, needs) = match verb {
            "pause" => ("suspendRequested", SUSPENDABLE),
            "resume" => ("resumeRequested", SUSPENDABLE),
            "cancel" => ("cancelRequested", KILLABLE),
            _ => return None,
        };
        (j.capable & needs != 0).then(|| (path.clone(), j.sender.clone(), signal))
    }

    /// The unfinished files that are still being written.
    fn busy(&self, now: i64) -> Vec<PathBuf> {
        self.files.iter().filter(|(_, f)| f.claimed || shows(f, now) || now - f.seen < SETTLE).map(|(p, _)| p.clone()).collect()
    }

    /// Whether anything can still change without the folder saying so.
    fn live(&self, now: i64) -> bool {
        self.jobs.values().any(|j| self.here(j)) || self.files.values().any(|f| now - f.moved < if f.grows { LEFT } else { STALL })
    }
}

fn shows(f: &Partial, now: i64) -> bool {
    f.grows && !f.claimed && now - f.seen >= SETTLE && now - f.moved < LEFT
}

struct Watch {
    track: Track,
    owner: Option<gio::OwnerId>,
    conn: Option<gio::DBusConnection>,
    objects: HashMap<String, gio::RegistrationId>,
    /// What stops watching each app that reports.
    senders: HashMap<String, Box<dyn FnOnce()>>,
    /// Watches the folder for as long as it is kept.
    _monitor: Option<gio::FileMonitor>,
    ticking: bool,
    shown: Vec<Running>,
    past: VecDeque<Past>,
}

thread_local! {
    static WATCH: RefCell<Option<Watch>> = const { RefCell::new(None) };
}

fn with<T>(f: impl FnOnce(&mut Watch) -> T) -> Option<T> {
    WATCH.with(|w| w.borrow_mut().as_mut().map(f))
}

/// Starts or stops following downloads. Stopped, nothing is watched or answered.
pub fn watch(on: bool) {
    if on == WATCH.with(|w| w.borrow().is_some()) {
        return;
    }
    if !on {
        let Some(w) = WATCH.with(|w| w.borrow_mut().take()) else { return };
        if let Some(conn) = w.conn {
            w.objects.into_values().for_each(|id| drop(conn.unregister_object(id)));
        }
        w.senders.into_values().for_each(|stop| stop());
        w.owner.into_iter().for_each(gio::bus_unown_name);
        return;
    }
    let folder = folder();
    let monitor = gio::File::for_path(&folder).monitor_directory(gio::FileMonitorFlags::WATCH_MOVES, gio::Cancellable::NONE).ok();
    if let Some(m) = &monitor {
        m.connect_changed(|_, file, other, event| moved(file.path(), other.and_then(|o| o.path()), event));
    }
    let track = Track { folder, since: glib::monotonic_time(), ..Track::default() };
    WATCH.with(|w| *w.borrow_mut() = Some(Watch { track, owner: None, conn: None, objects: HashMap::new(), senders: HashMap::new(), _monitor: monitor, ticking: false, shown: Vec::new(), past: VecDeque::new() }));
    // The name only, not org.kde.kuiserver: with that one taken, KDE's own apps would leave out
    // their copy dialogs.
    let owner = gio::bus_own_name(gio::BusType::Session, SERVER, gio::BusNameOwnerFlags::ALLOW_REPLACEMENT, |conn, _| serve(conn), |_, _| {}, |_, _| {});
    with(|w| w.owner = Some(owner));
    tick();
}

fn serve(conn: gio::DBusConnection) {
    let Some(iface) = gio::DBusNodeInfo::for_xml(XML).ok().and_then(|n| n.lookup_interface("org.kde.JobViewServerV2")) else { return };
    let id = conn.register_object("/JobViewServer", &iface).method_call(|conn, sender, _, _, _, params, call| {
        let entry: String = params.child_value(0).get().unwrap_or_default();
        // KDE's file copies show in their own windows.
        let path = sender.filter(|_| !entry.starts_with("org.kde.")).and_then(|s| request(&conn, s, params.child_value(1).get().unwrap_or(0)));
        match path.and_then(|p| glib::variant::ObjectPath::try_from(p).ok()) {
            Some(path) => call.return_value(Some(&(path,).to_variant())),
            None => call.return_dbus_error("org.freedesktop.DBus.Error.Failed", "Not followed"),
        }
    }).build();
    with(|w| {
        w.objects.extend(id.ok().map(|id| (String::new(), id)));
        w.conn = Some(conn);
    });
}

fn request(conn: &gio::DBusConnection, sender: &str, capable: i32) -> Option<String> {
    let iface = gio::DBusNodeInfo::for_xml(XML).ok()?.lookup_interface("org.kde.JobViewV3")?;
    // One app doesn't get to pile up jobs.
    let path = with(|w| (w.track.jobs.len() < 64).then(|| w.track.begin(sender, capable, glib::monotonic_time())))??;
    let id = conn.register_object(&path, &iface).method_call(|_, sender, path, _, method, params, call| {
        let (sender, now) = (sender.unwrap_or_default(), glib::monotonic_time());
        if method == "terminate" {
            let ended = with(|w| {
                let ended = w.track.end(path, sender, params.child_value(0).get().unwrap_or(1));
                let object = if w.track.jobs.contains_key(path) { None } else { w.objects.remove(path) };
                (ended, object.zip(w.conn.clone()))
            });
            if let Some((ended, object)) = ended {
                if let Some((id, conn)) = object {
                    let _ = conn.unregister_object(id);
                }
                tell(ended.into_iter().collect());
            }
        } else {
            with(|w| w.track.update(path, sender, &glib::VariantDict::new(Some(&params.child_value(0))), now));
            tell(Vec::new());
            tick();
        }
        call.return_value(None);
    }).build();
    let Ok(id) = id else {
        with(|w| w.track.jobs.remove(&path));
        return None;
    };
    let known = with(|w| {
        w.objects.insert(path.clone(), id);
        w.senders.contains_key(sender)
    })?;
    if !known {
        let watcher = gio::bus_watch_name_on_connection(conn, sender, gio::BusNameWatcherFlags::NONE, |_, _, _| {}, |_, name| gone(name));
        with(|w| w.senders.insert(sender.into(), Box::new(move || gio::bus_unwatch_name(watcher))));
    }
    Some(path)
}

fn gone(sender: &str) {
    let found = with(|w| {
        let ended = w.track.gone(sender);
        let left: Vec<String> = w.objects.keys().filter(|p| !p.is_empty() && !w.track.jobs.contains_key(*p)).cloned().collect();
        let ids: Vec<_> = left.iter().filter_map(|p| w.objects.remove(p)).collect();
        (ended, ids, w.conn.clone(), w.senders.remove(sender))
    });
    let Some((ended, ids, conn, watcher)) = found else { return };
    if let Some(conn) = conn {
        ids.into_iter().for_each(|id| drop(conn.unregister_object(id)));
    }
    watcher.into_iter().for_each(|stop| stop());
    // Its files may go on by themselves, or are left behind: nobody cancelled them.
    pass_on(ended, false);
}

fn moved(file: Option<PathBuf>, other: Option<PathBuf>, event: gio::FileMonitorEvent) {
    let Some(file) = file.filter(|f| unfinished(f)) else { return };
    let to = other.filter(|_| matches!(event, gio::FileMonitorEvent::Renamed | gio::FileMonitorEvent::MovedOut));
    if let Some(to) = to {
        let ended = with(|w| w.track.renamed(&file, &to)).flatten();
        tell(ended.into_iter().collect());
    }
    tick();
}

/// Looks at the unfinished files, now and each second while there is something to follow.
fn tick() {
    if with(|w| std::mem::replace(&mut w.ticking, true)) != Some(false) {
        return;
    }
    glib::spawn_future_local(async {
        loop {
            let Some(folder) = with(|w| w.track.folder.clone()) else { return };
            let found = gio::spawn_blocking(move || partials(&folder)).await.unwrap_or_default();
            let now = glib::monotonic_time();
            let Some(ended) = with(|w| w.track.scan(found, now)) else { return };
            tell(ended);
            if with(|w| {
                w.ticking = w.track.live(now);
                w.ticking
            }) != Some(true) {
                return;
            }
            glib::timeout_future(Duration::from_secs(1)).await;
        }
    });
}

fn partials(folder: &Path) -> Vec<(PathBuf, String, u64)> {
    let Ok(dir) = std::fs::read_dir(folder) else { return Vec::new() };
    dir.flatten().map(|e| e.path()).filter(|p| unfinished(p)).filter_map(|p| {
        let meta = std::fs::symlink_metadata(&p).ok().filter(|m| m.is_file())?;
        let name = final_name(&p, |p| p.exists());
        Some((p, name, meta.len()))
    }).collect()
}

/// Passes changes on to the dock.
fn tell(ended: Vec<Ended>) {
    pass_on(ended, true);
}

fn pass_on(ended: Vec<Ended>, over: bool) {
    let Some((changed, started)) = with(|w| {
        let now = glib::monotonic_time();
        let list = w.track.running(now);
        let changed = list != w.shown;
        if over {
            remember(&mut w.past, &w.shown, &ended, glib::real_time() / SECOND);
        }
        w.shown = list;
        (changed, w.track.started(now))
    }) else { return };
    if changed || !ended.is_empty() {
        crate::dock::downloads(&ended);
    }
    if !started.is_empty() {
        crate::dock::fly_to_downloads(started);
    }
}

pub fn running() -> Vec<Running> {
    with(|w| w.shown.clone()).unwrap_or_default()
}

/// Answers the Download Center in Files: `list`, `pause`, `resume`, `cancel` and `forget` with an
/// id, or `clear`.
pub fn answer(words: &[String]) -> String {
    let id = words.get(1).and_then(|w| w.parse::<u64>().ok());
    let done = match (words.first().map_or("list", String::as_str), id) {
        ("list", _) => return with(|w| listed(&w.track, &w.shown, &w.past, glib::monotonic_time())).unwrap_or_else(|| serde_json::json!({ "on": false })).to_string(),
        ("clear", _) => with(|w| w.past.clear()).is_some(),
        ("forget", Some(id)) => with(|w| {
            let before = w.past.len();
            w.past.retain(|p| p.id != id);
            w.past.len() < before
        }).unwrap_or(false),
        (verb @ ("pause" | "resume" | "cancel"), Some(id)) => {
            let asked = with(|w| w.track.asked(id, verb).zip(w.conn.clone())).flatten();
            asked.is_some_and(|((path, sender, signal), conn)| conn.emit_signal(Some(&sender), &path, "org.kde.JobViewV3", signal, None).is_ok())
        }
        _ => return "downloads list | pause ID | resume ID | cancel ID | forget ID | clear".into(),
    };
    if done { "ok".into() } else { "no".into() }
}

fn listed(track: &Track, shown: &[Running], past: &VecDeque<Past>, now: i64) -> serde_json::Value {
    let running: Vec<_> = shown.iter().map(|r| serde_json::json!({
        "id": r.id, "name": r.name, "status": status(std::slice::from_ref(r)), "share": r.share(), "paused": r.paused, "pause": r.can.0, "cancel": r.can.1,
    })).collect();
    let past: Vec<_> = past.iter().map(|p| serde_json::json!({
        "id": p.id, "name": p.name, "uri": p.path.as_ref().map(|p| gio::File::for_path(p).uri().to_string()), "size": p.size, "at": p.at,
    })).collect();
    let busy: Vec<_> = track.busy(now).iter().map(|p| gio::File::for_path(p).uri().to_string()).collect();
    serde_json::json!({ "on": true, "running": running, "past": past, "busy": busy })
}

/// The newest things in the folder, with their icons. Call it on a worker.
pub fn latest(folder: &Path, most: usize) -> Vec<(PathBuf, gio::Icon)> {
    let Ok(dir) = std::fs::read_dir(folder) else { return Vec::new() };
    let names: Vec<PathBuf> = dir.flatten().map(|e| e.path()).collect();
    // The empty files Firefox keeps in place of what it's still downloading.
    let coming: Vec<String> = names.iter().filter(|p| unfinished(p)).map(|p| final_name(p, |p| p.exists())).collect();
    let mut found: Vec<_> = names.into_iter().filter_map(|p| {
        let name = p.file_name()?.to_string_lossy().into_owned();
        if name.starts_with('.') || unfinished(&p) || coming.contains(&name) {
            return None;
        }
        let meta = std::fs::metadata(&p).ok()?;
        // When it arrived. Its modified date may be the server's.
        Some((meta.created().or_else(|_| meta.modified()).ok()?, p, meta.is_dir()))
    }).collect();
    found.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
    found.into_iter().take(most).map(|(_, p, dir)| {
        let icon = if dir { gio::content_type_get_icon("inode/directory") } else { kit::recent::icon(&p) };
        (p, icon)
    }).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dict(pairs: &[(&str, glib::Variant)]) -> glib::VariantDict {
        let d = glib::VariantDict::new(None);
        pairs.iter().for_each(|(k, v)| d.insert_value(k, v));
        d
    }

    fn track() -> Track {
        Track { folder: "/d".into(), since: -60 * SECOND, ..Track::default() }
    }

    fn file(name: &str, size: u64) -> (PathBuf, String, u64) {
        let p = Path::new("/d").join(name);
        let shown = final_name(&p, |_| false);
        (p, shown, size)
    }

    #[test]
    fn a_reported_download_shows_its_share_and_ends_finished_or_cancelled() {
        for (code, path) in [(0, Some(PathBuf::from("/d/a.zip"))), (1, None)] {
            let mut t = track();
            let job = t.begin(":1.5", 3, 0);
            t.update(&job, ":1.5", &dict(&[("totalBytes", 1000u64.to_variant())]), 0);
            assert!(t.running(0).is_empty(), "where it goes isn't known yet");
            t.update(&job, ":1.5", &dict(&[("descriptionValue2", "/d/a.zip".to_variant())]), 0);
            t.update(&job, ":1.5", &dict(&[("processedBytes", 620u64.to_variant()), ("speed", 10u64.to_variant())]), SECOND);
            let list = t.running(SECOND);
            assert_eq!((list[0].name.as_str(), list[0].share()), ("a.zip", Some(0.62)));
            assert_eq!(status(&list).replace('\u{a0}', " "), "62% · 10 bytes/s · 38 s left");
            // Someone else can't change or end it.
            t.update(&job, ":1.9", &dict(&[("processedBytes", 1u64.to_variant())]), SECOND);
            assert_eq!(t.end(&job, ":1.9", 0), None);
            assert_eq!(t.running(SECOND)[0].done, 620);
            assert!(status(&t.running(20 * SECOND)).ends_with("Waiting"));
            let id = list[0].id;
            assert_eq!(t.end(&job, ":1.5", code), Some(Ended { id, path }));
            assert!(t.running(SECOND).is_empty());
        }
    }

    #[test]
    fn jobs_outside_the_folder_are_left_out() {
        let mut t = track();
        let job = t.begin(":1.5", 3, 0);
        t.update(&job, ":1.5", &dict(&[("descriptionValue2", "/dother/a.zip".to_variant())]), 0);
        assert!(t.running(0).is_empty());
        assert_eq!(t.end(&job, ":1.5", 0), None);
    }

    #[test]
    fn an_unfinished_file_shows_once_it_grows_then_waits_and_finishes() {
        let mut t = track();
        assert!(t.scan(vec![file("old.zip.crdownload", 500), file("a.zip.part", 0)], 0).is_empty());
        t.scan(vec![file("old.zip.crdownload", 500), file("a.zip.part", 1000)], SECOND);
        assert!(t.running(SECOND).is_empty(), "its browser may still report it");
        t.scan(vec![file("old.zip.crdownload", 500), file("a.zip.part", 2000)], 2 * SECOND);
        let list = t.running(2 * SECOND);
        assert_eq!(list.len(), 1, "a leftover doesn't show");
        assert_eq!((list[0].name.as_str(), list[0].done, list[0].speed, list[0].share()), ("a.zip", 2000, 1000, None));
        assert!(t.running(13 * SECOND)[0].waiting);
        assert!(t.running(400 * SECOND).is_empty() && !t.live(400 * SECOND));
        let done = t.renamed(Path::new("/d/a.zip.part"), Path::new("/d/a.zip"));
        assert_eq!(done, Some(Ended { id: list[0].id, path: Some("/d/a.zip".into()) }));
    }

    #[test]
    fn an_unfinished_file_that_disappears_was_cancelled() {
        let mut t = track();
        for i in 0..4 {
            t.scan(vec![file("a.zip.part", 1000 * i)], i as i64 * SECOND);
        }
        let id = t.running(3 * SECOND)[0].id;
        assert_eq!(t.scan(Vec::new(), 4 * SECOND), [Ended { id, path: None }]);
    }

    #[test]
    fn a_reported_download_and_its_file_show_once() {
        let mut t = track();
        t.scan(vec![file("Unconfirmed 12.crdownload", 0), file("Unconfirmed 34.crdownload", 0)], 0);
        let job = t.begin(":1.5", 3, 0);
        t.update(&job, ":1.5", &dict(&[("descriptionValue2", "/d/a.zip".to_variant()), ("processedBytes", 5000u64.to_variant())]), 0);
        for i in 1..5 {
            t.scan(vec![file("Unconfirmed 12.crdownload", 100 * i), file("Unconfirmed 34.crdownload", 5000 * i)], i as i64 * SECOND);
        }
        let names = |t: &Track, now| t.running(now).into_iter().map(|r| (r.name, r.done)).collect::<Vec<_>>();
        assert_eq!(names(&t, 4 * SECOND), [("a.zip".to_string(), 5000), ("Download".to_string(), 400)]);
        // Chrome takes the name before it's done. That's still the same download.
        assert_eq!(t.renamed(Path::new("/d/Unconfirmed 34.crdownload"), Path::new("/d/a.zip.crdownload")), None);
        assert_eq!(t.running(4 * SECOND).len(), 2);
        assert_eq!(t.renamed(Path::new("/d/a.zip.crdownload"), Path::new("/d/a.zip")), None, "the browser says when it's done");
        assert!(t.end(&job, ":1.5", 0).is_some());
        assert_eq!(names(&t, 4 * SECOND).len(), 1);
    }

    #[test]
    fn a_file_shows_by_itself_when_its_browser_stops_reporting() {
        let mut t = track();
        let job = t.begin(":1.5", 3, 0);
        t.update(&job, ":1.5", &dict(&[("descriptionValue2", "/d/a.zip".to_variant())]), 0);
        for i in 0..4 {
            t.scan(vec![file("a.zip.crdownload", 100 * i)], i as i64 * SECOND);
        }
        assert_eq!(t.running(3 * SECOND).len(), 1);
        assert_eq!(t.gone(":1.5").len(), 1);
        assert!(t.running(3 * SECOND).is_empty(), "it may have quit");
        t.scan(vec![file("a.zip.crdownload", 400)], 4 * SECOND);
        assert_eq!((t.running(4 * SECOND)[0].done, t.jobs.len()), (400, 0));
    }

    #[test]
    fn a_download_is_told_as_new_once() {
        let mut t = track();
        let job = t.begin(":1.5", 3, 0);
        assert!(t.started(0).is_empty(), "where it goes isn't known yet");
        t.update(&job, ":1.5", &dict(&[("descriptionValue2", "/d/a.zip".to_variant())]), 0);
        assert_eq!((t.started(0), t.started(0).len()), (vec!["a.zip".to_string()], 0));
        for i in 0..4 {
            t.scan(vec![file("a.zip.crdownload", 100 * i), file("b.zip.part", 100 * i), file("old.zip.part", 9)], i as i64 * SECOND);
        }
        assert_eq!((t.started(3 * SECOND), t.started(3 * SECOND).len()), (vec!["b.zip".to_string()], 0));
        // The file of a browser that stopped reporting isn't new, nor is a leftover that goes on.
        t.gone(":1.5");
        t.scan(vec![file("a.zip.crdownload", 900), file("old.zip.part", 99)], 6 * SECOND);
        assert_eq!((t.running(6 * SECOND).len(), t.started(6 * SECOND).len()), (2, 0));
    }

    #[test]
    fn downloads_under_way_when_following_begins_are_not_new() {
        let mut t = Track { since: 0, ..track() };
        let job = t.begin(":1.5", 3, SECOND);
        t.update(&job, ":1.5", &dict(&[("descriptionValue2", "/d/a.zip".to_variant())]), SECOND);
        for i in 0..5 {
            t.scan(vec![file("b.zip.part", 100 * i)], i as i64 * SECOND);
        }
        assert_eq!((t.running(4 * SECOND).len(), t.started(4 * SECOND).len()), (2, 0));
    }

    #[test]
    fn what_ended_is_remembered_newest_first_up_to_a_limit() {
        let r = |id, done, total| Running { id, name: format!("{id}.zip"), done, total, speed: 0, waiting: false, paused: false, can: (false, false) };
        let mut past = VecDeque::new();
        remember(&mut past, &[r(1, 90, Some(100)), r(2, 40, Some(100))], &[Ended { id: 1, path: Some("/d/one.zip".into()) }, Ended { id: 2, path: None }, Ended { id: 3, path: None }], 7);
        assert_eq!(past, [Past { id: 2, name: "2.zip".into(), path: None, size: 40, at: 7 }, Past { id: 1, name: "one.zip".into(), path: Some("/d/one.zip".into()), size: 100, at: 7 }], "one that never showed is left out");
        for id in 10..200 {
            remember(&mut past, &[], &[Ended { id, path: Some(format!("/d/{id}").into()) }], 8);
        }
        assert_eq!((past.len(), past[0].id), (PAST, 199));
    }

    #[test]
    fn only_a_download_that_allows_it_is_paused_or_cancelled() {
        let mut t = track();
        let dest = |name: &str| dict(&[("descriptionValue2", name.to_variant())]);
        let (both, stops, outside) = (t.begin(":1.5", 3, 0), t.begin(":1.6", 1, 0), t.begin(":1.7", 3, 0));
        t.update(&both, ":1.5", &dest("/d/a.zip"), 0);
        t.update(&stops, ":1.6", &dest("/d/b.zip"), 0);
        t.update(&outside, ":1.7", &dest("/dother/c.zip"), 0);
        assert_eq!(t.asked(1, "pause"), Some((both.clone(), ":1.5".into(), "suspendRequested")));
        assert_eq!(t.asked(1, "resume").unwrap().2, "resumeRequested");
        assert_eq!(t.asked(2, "cancel"), Some((stops, ":1.6".into(), "cancelRequested")));
        assert_eq!([t.asked(2, "pause"), t.asked(3, "cancel"), t.asked(9, "cancel"), t.asked(1, "delete")], [None, None, None, None]);
    }

    /// Files reads this format; its own test has the same names.
    #[test]
    fn files_is_told_what_runs_what_ended_and_which_files_are_busy() {
        let mut t = track();
        let job = t.begin(":1.5", 3, 0);
        t.update(&job, ":1.5", &dict(&[("descriptionValue2", "/d/a b.zip".to_variant()), ("totalBytes", 100u64.to_variant()), ("processedBytes", 62u64.to_variant())]), 0);
        t.scan(vec![file("a b.zip.crdownload", 62), file("old.part", 5)], 0);
        let past = VecDeque::from([Past { id: 9, name: "c.zip".into(), path: Some("/d/c.zip".into()), size: 5, at: 7 }]);
        let now = 3 * SECOND;
        assert_eq!(listed(&t, &t.running(now), &past, now), serde_json::json!({
            "on": true,
            "running": [{ "id": 1, "name": "a b.zip", "status": "62%", "share": 0.62, "paused": false, "pause": true, "cancel": true }],
            "past": [{ "id": 9, "name": "c.zip", "uri": "file:///d/c.zip", "size": 5, "at": 7 }],
            "busy": ["file:///d/a%20b.zip.crdownload"],
        }));
    }

    #[test]
    fn several_downloads_are_told_together() {
        let r = |done, total| Running { id: 1, name: "a".into(), done, total, speed: 500_000, waiting: false, paused: false, can: (false, false) };
        let all = |l: &[Running]| status(l).replace('\u{a0}', " ");
        assert_eq!(all(&[r(25, Some(100)), r(75, Some(100))]), "2 downloads · 50% · 1.0 MB/s");
        assert_eq!(share(&[r(25, Some(100)), r(75, None)]), None);
        assert_eq!(all(&[r(3_000_000, None)]), "3.0 MB · 500.0 kB/s");
        assert_eq!([left(0), left(59), left(61), left(3569), left(3600), left(9000)], ["1 s left", "59 s left", "1 min left", "59 min left", "1 h left", "3 h left"]);
    }

    #[test]
    fn the_newest_things_come_first_without_unfinished_ones() {
        let dir = std::env::temp_dir().join(format!("digit-downloads-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        for name in ["one.txt", "two.txt", ".hidden", "b.zip", "b.Xy12Ab_9.zip.part", "c.crdownload"] {
            std::fs::write(dir.join(name), name).unwrap();
            std::thread::sleep(Duration::from_millis(12));
        }
        let names: Vec<_> = latest(&dir, 5).into_iter().map(|(p, _)| p.file_name().unwrap().to_owned()).collect();
        assert_eq!(names, ["two.txt", "one.txt"]);
        assert_eq!(partials(&dir).len(), 2);
        std::fs::remove_dir_all(&dir).unwrap();
        assert!(latest(&dir, 5).is_empty() && partials(&dir).is_empty());
    }
}
