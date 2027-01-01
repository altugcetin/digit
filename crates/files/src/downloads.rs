//! The Download Center: a page of its own, and the strip on top of the Downloads folder. The
//! shell follows the downloads and is asked about them over its socket, only while one of these
//! is on screen. What a browser left unfinished is found in the folder.

use crate::pane::{size_text, when};
use gtk::{gio, glib, pango, prelude::*};
use std::cell::{Cell, RefCell};
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::rc::{Rc, Weak};
use std::time::Duration;

/// An unfinished file written to this lately may still be coming, whoever writes it.
const FRESH: i64 = 60;

pub fn place() -> gio::File {
    gio::File::for_uri(kit::downloads::CENTER)
}

pub fn is(f: &gio::File) -> bool {
    f.has_uri_scheme("digit-downloads")
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
enum Shell {
    On,
    /// Downloads is turned off in Settings.
    Off,
    #[default]
    Away,
}

#[derive(Clone, Debug, PartialEq)]
struct Run {
    id: u64,
    name: String,
    status: String,
    share: Option<f64>,
    paused: bool,
    can: (bool, bool),
}

/// A file a browser left behind.
#[derive(Clone, Debug, PartialEq)]
struct Left {
    uri: String,
    name: String,
    size: u64,
    at: i64,
}

#[derive(Clone, Debug, PartialEq)]
struct Past {
    id: u64,
    name: String,
    /// Where it is, unless it was cancelled.
    uri: Option<String>,
    size: u64,
    at: i64,
    there: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
struct State {
    shell: Shell,
    running: Vec<Run>,
    left: Vec<Left>,
    past: Vec<Past>,
}

fn ask(words: &[&str]) -> std::io::Result<String> {
    let mut stream = UnixStream::connect(glib::user_runtime_dir().join("digit.sock"))?;
    stream.set_write_timeout(Some(Duration::from_secs(1)))?;
    stream.set_read_timeout(Some(Duration::from_secs(3)))?;
    serde_json::to_writer(&mut stream, words)?;
    stream.write_all(b"\n")?;
    let mut reply = String::new();
    BufReader::new(stream).read_line(&mut reply)?;
    Ok(reply.trim().to_owned())
}

/// The shell's answer, and the unfinished files it says are still being written.
fn read(reply: &str) -> (State, Vec<String>) {
    let Ok(v) = serde_json::from_str::<serde_json::Value>(reply) else { return Default::default() };
    let list = |key: &str| v[key].as_array().cloned().unwrap_or_default();
    let text = |v: &serde_json::Value| v.as_str().unwrap_or_default().to_string();
    let state = State {
        shell: if v["on"].as_bool() == Some(true) { Shell::On } else { Shell::Off },
        running: list("running").iter().filter_map(|r| Some(Run {
            id: r["id"].as_u64()?,
            name: text(&r["name"]),
            status: text(&r["status"]),
            share: r["share"].as_f64(),
            paused: r["paused"].as_bool()?,
            can: (r["pause"].as_bool()?, r["cancel"].as_bool()?),
        })).collect(),
        left: Vec::new(),
        past: list("past").iter().filter_map(|p| Some(Past {
            id: p["id"].as_u64()?,
            name: text(&p["name"]),
            uri: p["uri"].as_str().map(str::to_string),
            size: p["size"].as_u64()?,
            at: p["at"].as_i64()?,
            there: false,
        })).collect(),
    };
    (state, list("busy").iter().map(text).collect())
}

/// The unfinished files in `folder` that nothing writes to any more, the newest first.
fn left(folder: &std::path::Path, busy: &[String], now: i64) -> Vec<Left> {
    let Ok(dir) = std::fs::read_dir(folder) else { return Vec::new() };
    let mut out: Vec<Left> = dir.flatten().map(|e| e.path()).filter(|p| kit::downloads::unfinished(p)).filter_map(|p| {
        let meta = std::fs::symlink_metadata(&p).ok().filter(|m| m.is_file())?;
        let at = meta.modified().ok()?.duration_since(std::time::UNIX_EPOCH).ok()?.as_secs() as i64;
        let uri = gio::File::for_path(&p).uri().to_string();
        (now - at >= FRESH && !busy.contains(&uri)).then(|| Left { uri, name: kit::downloads::final_name(&p, |p| p.exists()), size: meta.len(), at })
    }).collect();
    out.sort_by(|a, b| b.at.cmp(&a.at).then_with(|| a.uri.cmp(&b.uri)));
    out
}

/// How everything is now. Call it on a worker.
fn look() -> State {
    let (mut state, busy) = ask(&["downloads", "list"]).map(|r| read(&r)).unwrap_or_default();
    state.left = left(&kit::downloads::folder(), &busy, glib::real_time() / 1_000_000);
    for p in &mut state.past {
        let meta = p.uri.as_ref().and_then(|u| gio::File::for_uri(u).path()).and_then(|p| std::fs::metadata(p).ok());
        p.there = meta.is_some();
        if let Some(m) = meta.filter(|m| m.is_file()) {
            p.size = m.len();
        }
    }
    state
}

#[derive(Clone, Debug, PartialEq)]
enum Do {
    /// Something the shell does to the download with this id.
    Shell(&'static str, u64),
    Open(String),
    Show(String),
    Trash(String),
}

fn run(what: &Do) {
    match what {
        Do::Shell(verb, id) => tell(vec!["downloads".into(), (*verb).into(), id.to_string()]),
        Do::Open(uri) => crate::ops::open(&[gio::File::for_uri(uri)]),
        Do::Show(uri) => {
            let file = gio::File::for_uri(uri);
            if let Some(dir) = file.parent() {
                crate::go(&dir);
                crate::select_later(&file);
            }
        }
        Do::Trash(uri) => crate::ops::trash(vec![gio::File::for_uri(uri)]),
    }
}

fn tell(words: Vec<String>) {
    glib::spawn_future_local(async move {
        let reply = gio::spawn_blocking(move || ask(&words.iter().map(String::as_str).collect::<Vec<_>>())).await;
        match reply {
            Ok(Ok(s)) if s == "ok" => {}
            Ok(Ok(_)) => crate::toast("That download is already over"),
            _ => crate::toast("Could not reach Digit"),
        }
        show(gio::spawn_blocking(look).await.unwrap_or_default());
    });
}

struct Act {
    glyph: &'static str,
    tip: &'static str,
    what: Do,
}

/// What a row shows.
struct Line {
    key: String,
    name: String,
    sub: String,
    /// The bar under the name, moving to and fro when the size isn't known.
    bar: Option<Option<f64>>,
    acts: Vec<Act>,
}

fn act(glyph: &'static str, tip: &'static str, what: Do) -> Act {
    Act { glyph, tip, what }
}

fn date(at: i64) -> String {
    glib::DateTime::from_unix_local(at).map(|t| when(&t)).unwrap_or_default()
}

fn running(r: &Run) -> Line {
    let mut acts = Vec::new();
    if r.can.0 {
        acts.push(if r.paused { act("play_arrow", "Resume", Do::Shell("resume", r.id)) } else { act("pause", "Pause", Do::Shell("pause", r.id)) });
    }
    if r.can.1 {
        acts.push(act("close", "Cancel", Do::Shell("cancel", r.id)));
    }
    Line { key: r.id.to_string(), name: r.name.clone(), sub: r.status.clone(), bar: Some(r.share), acts }
}

fn unfinished(l: &Left) -> Line {
    let acts = vec![act("delete", "Move to Trash", Do::Trash(l.uri.clone()))];
    Line { key: l.uri.clone(), name: l.name.clone(), sub: format!("{} · {}", size_text(l.size), date(l.at)), bar: None, acts }
}

fn finished(p: &Past) -> Line {
    let mut acts = Vec::new();
    if let Some(uri) = p.uri.as_ref().filter(|_| p.there) {
        acts.push(act("open_in_new", "Open", Do::Open(uri.clone())));
        acts.push(act("folder_open", "Show in Folder", Do::Show(uri.clone())));
    }
    acts.push(act("close", "Remove from list", Do::Shell("forget", p.id)));
    let how = if p.uri.is_none() { "Cancelled".into() } else if p.there { size_text(p.size) } else { "No longer there".into() };
    Line { key: p.id.to_string(), name: p.name.clone(), sub: format!("{how} · {}", date(p.at)), bar: None, acts }
}

struct Row {
    key: String,
    root: gtk::Box,
    name: gtk::Label,
    sub: gtk::Label,
    icon: gtk::Image,
    bar: gtk::ProgressBar,
    end: gtk::Box,
    buttons: RefCell<Vec<gtk::Button>>,
    acts: Rc<RefCell<Vec<Act>>>,
}

impl Row {
    fn new(key: &str) -> Rc<Row> {
        let root = gtk::Box::new(gtk::Orientation::Horizontal, 12);
        root.add_css_class("download");
        let icon = gtk::Image::new();
        icon.set_pixel_size(32);
        root.append(&icon);
        let col = gtk::Box::new(gtk::Orientation::Vertical, 3);
        col.set_hexpand(true);
        col.set_valign(gtk::Align::Center);
        let (name, sub) = (kit::ui::text("", "name"), kit::ui::text("", "sub"));
        name.set_ellipsize(pango::EllipsizeMode::Middle);
        sub.set_ellipsize(pango::EllipsizeMode::End);
        let bar = gtk::ProgressBar::new();
        bar.set_pulse_step(0.2);
        col.append(&name);
        col.append(&bar);
        col.append(&sub);
        root.append(&col);
        let end = gtk::Box::new(gtk::Orientation::Horizontal, 4);
        end.set_valign(gtk::Align::Center);
        root.append(&end);
        let row = Rc::new(Row { key: key.into(), root, name, sub, icon, bar, end, buttons: RefCell::default(), acts: Rc::default() });
        let twice = gtk::GestureClick::new();
        let acts = row.acts.clone();
        twice.connect_released(move |_, n, _, _| {
            let open = acts.borrow().iter().map(|a| a.what.clone()).find(|w| matches!(w, Do::Open(_)));
            if let Some(open) = open.filter(|_| n == 2) {
                run(&open);
            }
        });
        row.root.add_controller(twice);
        row
    }

    /// Takes in `line`. A button keeps its place, and stays under the pointer.
    fn set(&self, line: Line) {
        if self.name.text() != line.name || self.icon.gicon().is_none() {
            self.name.set_text(&line.name);
            // By its name, or its picture once it's there.
            let there = line.acts.iter().find_map(|a| if let Do::Open(uri) = &a.what { gio::File::for_uri(uri).path() } else { None });
            self.icon.set_from_gicon(&kit::recent::icon(&there.unwrap_or_else(|| line.name.clone().into())));
        }
        self.sub.set_text(&line.sub);
        self.bar.set_visible(line.bar.is_some());
        match line.bar {
            Some(Some(share)) => self.bar.set_fraction(share),
            Some(None) => self.bar.pulse(),
            None => {}
        }
        let mut buttons = self.buttons.borrow_mut();
        while buttons.len() > line.acts.len() {
            if let Some(b) = buttons.pop() {
                self.end.remove(&b);
            }
        }
        for (i, a) in line.acts.iter().enumerate() {
            if i == buttons.len() {
                let b = kit::app::control(a.glyph, "");
                let acts = self.acts.clone();
                b.connect_clicked(move |_| {
                    let what = acts.borrow().get(i).map(|a| a.what.clone());
                    if let Some(what) = what {
                        run(&what);
                    }
                });
                self.end.append(&b);
                buttons.push(b);
            }
            if let Some(l) = buttons[i].child().and_downcast::<gtk::Label>() {
                l.set_text(a.glyph);
            }
            buttons[i].set_tooltip_text(Some(a.tip));
        }
        *self.acts.borrow_mut() = line.acts;
    }
}

struct Group {
    root: gtk::Box,
    rows: RefCell<Vec<Rc<Row>>>,
}

impl Group {
    fn new(title: &str) -> Group {
        let root = gtk::Box::new(gtk::Orientation::Vertical, 0);
        root.append(&kit::ui::text(title, "group-title"));
        root.set_visible(false);
        Group { root, rows: RefCell::default() }
    }

    fn set(&self, lines: Vec<Line>) {
        self.root.set_visible(!lines.is_empty());
        let mut old = self.rows.take();
        let mut rows: Vec<Rc<Row>> = Vec::new();
        let mut above = self.root.first_child();
        for line in lines {
            let row = match old.iter().position(|r| r.key == line.key) {
                Some(i) => old.remove(i),
                None => {
                    let row = Row::new(&line.key);
                    self.root.append(&row.root);
                    row
                }
            };
            if row.root.prev_sibling() != above {
                self.root.reorder_child_after(&row.root, above.as_ref());
            }
            row.set(line);
            above = Some(row.root.clone().upcast());
            rows.push(row);
        }
        old.iter().for_each(|r| self.root.remove(&r.root));
        *self.rows.borrow_mut() = rows;
    }
}

/// The page, or the strip with only what isn't finished.
pub struct Center {
    pub root: gtk::Box,
    full: bool,
    on: Cell<bool>,
    /// On screen whenever this could be: an empty strip isn't.
    host: glib::WeakRef<gtk::Widget>,
    groups: [Group; 3],
    note: gtk::Label,
    clear: gtk::Button,
    empty: gtk::Box,
    shown: RefCell<Option<State>>,
}

impl Center {
    pub fn new(host: &gtk::Box, full: bool) -> Rc<Center> {
        let root = gtk::Box::new(gtk::Orientation::Vertical, 0);
        let groups = [Group::new("Downloading"), Group::new("Unfinished"), Group::new("Finished")];
        let list = gtk::Box::new(gtk::Orientation::Vertical, 0);
        groups.iter().for_each(|g| list.append(&g.root));
        let scroll = gtk::ScrolledWindow::new();
        scroll.set_hscrollbar_policy(gtk::PolicyType::Never);
        scroll.set_child(Some(&list));
        let note = kit::ui::text("", "sub");
        note.set_ellipsize(pango::EllipsizeMode::End);
        note.set_hexpand(true);
        let clear = kit::ui::button("Clear", "");
        clear.set_tooltip_text(Some("Empties the list and keeps the files"));
        clear.connect_clicked(|_| tell(vec!["downloads".into(), "clear".into()]));
        let empty = gtk::Box::new(gtk::Orientation::Vertical, 8);
        empty.set_valign(gtk::Align::Center);
        empty.set_can_target(false);
        let glyph = kit::ui::sym("download");
        glyph.add_css_class("empty-icon");
        empty.append(&glyph);
        let text = kit::ui::text("No downloads yet", "dim");
        text.set_halign(gtk::Align::Center);
        empty.append(&text);
        if full {
            let head = gtk::Box::new(gtk::Orientation::Horizontal, 8);
            head.add_css_class("downloads-head");
            head.append(&note);
            let folder = kit::ui::button("Open Folder", "");
            folder.connect_clicked(|_| crate::go(&gio::File::for_path(kit::downloads::folder())));
            head.append(&folder);
            head.append(&clear);
            root.append(&head);
            let over = gtk::Overlay::new();
            over.set_vexpand(true);
            over.set_child(Some(&scroll));
            over.add_overlay(&empty);
            root.append(&over);
        } else {
            // A few rows, and never the whole folder's room.
            scroll.set_propagate_natural_height(true);
            scroll.set_max_content_height(240);
            root.append(&scroll);
        }
        root.set_visible(false);
        let c = Rc::new(Center { root, full, on: Cell::new(false), host: host.upcast_ref::<gtk::Widget>().downgrade(), groups, note, clear, empty, shown: RefCell::default() });
        CENTERS.with(|l| {
            let mut l = l.borrow_mut();
            l.retain(|c| c.strong_count() > 0);
            l.push(Rc::downgrade(&c));
        });
        host.connect_map(|_| follow());
        c
    }

    /// Shows it, or puts it away.
    pub fn set_on(&self, on: bool) {
        if self.on.replace(on) == on {
            return;
        }
        // What it showed may be old by now.
        self.shown.take();
        self.root.set_visible(on && self.full);
        if on {
            self.set(&State::default());
            self.note.set_text("");
            follow();
        }
    }

    fn wanted(&self) -> bool {
        self.on.get() && self.host.upgrade().is_some_and(|h| h.is_mapped())
    }

    fn set(&self, state: &State) {
        let moving = state.running.iter().any(|r| r.share.is_none() && !r.paused);
        if !self.on.get() || !moving && self.shown.borrow().as_ref() == Some(state) {
            return;
        }
        self.groups[0].set(state.running.iter().map(running).collect());
        self.groups[1].set(state.left.iter().map(unfinished).collect());
        if self.full {
            self.groups[2].set(state.past.iter().map(finished).collect());
            self.clear.set_sensitive(!state.past.is_empty());
            self.note.set_text(match state.shell {
                Shell::On => "Kept until you log out",
                Shell::Off => "To follow downloads, turn on Downloads under Dock in Settings",
                Shell::Away => "Digit isn't running, so downloads can't be followed",
            });
        }
        let any = self.groups.iter().any(|g| g.root.get_visible());
        self.empty.set_visible(!any);
        self.root.set_visible(self.full || any);
        *self.shown.borrow_mut() = Some(state.clone());
    }
}

thread_local! {
    static CENTERS: RefCell<Vec<Weak<Center>>> = const { RefCell::new(Vec::new()) };
    static FOLLOWING: Cell<bool> = const { Cell::new(false) };
}

fn centers() -> Vec<Rc<Center>> {
    CENTERS.with(|l| l.borrow().iter().filter_map(Weak::upgrade).collect())
}

fn show(state: State) {
    centers().iter().for_each(|c| c.set(&state));
}

/// Looks each second, for as long as something shows it.
fn follow() {
    if !centers().iter().any(|c| c.wanted()) || FOLLOWING.with(|f| f.replace(true)) {
        return;
    }
    glib::spawn_future_local(async {
        while centers().iter().any(|c| c.wanted()) {
            show(gio::spawn_blocking(look).await.unwrap_or_default());
            glib::timeout_future_seconds(1).await;
        }
        FOLLOWING.with(|f| f.set(false));
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    /// As the shell writes it; its own test has the same names.
    const REPLY: &str = r#"{"on":true,"running":[{"id":1,"name":"a b.zip","status":"62%","share":0.62,"paused":false,"pause":true,"cancel":true}],
        "past":[{"id":9,"name":"c.zip","uri":"file:///d/c.zip","size":5,"at":7}],"busy":["file:///d/a%20b.zip.crdownload"]}"#;

    #[test]
    fn the_shells_answer_is_read() {
        let (state, busy) = read(&REPLY.replace('\n', ""));
        assert_eq!(state.running, [Run { id: 1, name: "a b.zip".into(), status: "62%".into(), share: Some(0.62), paused: false, can: (true, true) }]);
        assert_eq!(state.past, [Past { id: 9, name: "c.zip".into(), uri: Some("file:///d/c.zip".into()), size: 5, at: 7, there: false }]);
        assert_eq!((state.shell, busy), (Shell::On, vec!["file:///d/a%20b.zip.crdownload".to_string()]));
        assert_eq!((read(r#"{"on":false}"#).0.shell, read("no such thing").0.shell), (Shell::Off, Shell::Away));
    }

    #[test]
    fn only_files_nothing_writes_to_are_left_behind() {
        let dir = std::env::temp_dir().join(format!("digit-left-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        for name in ["busy.zip.crdownload", "old.iso.part", "done.zip"] {
            std::fs::write(dir.join(name), "12345").unwrap();
        }
        let now = glib::real_time() / 1_000_000;
        let busy = [gio::File::for_path(dir.join("busy.zip.crdownload")).uri().to_string()];
        assert!(left(&dir, &busy, now).is_empty(), "it may still be coming");
        let found = left(&dir, &busy, now + FRESH + 1);
        assert_eq!(found.iter().map(|l| (l.name.as_str(), l.size)).collect::<Vec<_>>(), [("old.iso", 5)]);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn rows_offer_what_can_be_done() {
        let tips = |l: Line| l.acts.iter().map(|a| a.tip).collect::<Vec<_>>();
        let run = |paused, can| Run { id: 1, name: "a".into(), status: String::new(), share: None, paused, can };
        assert_eq!(tips(running(&run(false, (true, true)))), ["Pause", "Cancel"]);
        assert_eq!(tips(running(&run(true, (true, true)))), ["Resume", "Cancel"]);
        assert!(tips(running(&run(false, (false, false)))).is_empty());
        let past = |uri: Option<&str>, there| finished(&Past { id: 1, name: "a".into(), uri: uri.map(Into::into), size: 5, at: 7, there });
        assert_eq!(tips(past(Some("file:///a"), true)), ["Open", "Show in Folder", "Remove from list"]);
        let gone = past(Some("file:///a"), false);
        assert!(gone.sub.starts_with("No longer there"));
        assert_eq!(tips(gone), ["Remove from list"]);
        assert!(past(None, false).sub.starts_with("Cancelled"));
    }

    #[test]
    fn the_page_and_the_strip_follow_and_keep_their_buttons() {
        if !crate::alone("downloads::tests::the_page_and_the_strip_follow_and_keep_their_buttons") || gtk::init().is_err() {
            return;
        }
        let dir = std::env::temp_dir().join(format!("digit-center-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = crate::pane::Pane::new(&gio::File::for_path(&dir));
        assert!(!p.center.root.get_visible());
        p.go(&place(), true);
        assert!(p.center.root.get_visible() && p.dir.file().is_none() && p.can_back());
        assert!(!crate::groups::can(&p.location()));
        let run = |id, share, paused| Run { id, name: format!("{id}.zip"), status: String::new(), share: Some(share), paused, can: (true, true) };
        let mut state = State { shell: Shell::On, running: vec![run(1, 0.1, false)], ..State::default() };
        p.center.set(&state);
        let first = p.center.groups[0].rows.borrow()[0].clone();
        let pause = first.buttons.borrow()[0].clone();
        assert!(!p.center.empty.get_visible());
        state.running = vec![run(2, 0.0, false), run(1, 0.5, true)];
        p.center.set(&state);
        {
            let rows = p.center.groups[0].rows.borrow();
            assert!(Rc::ptr_eq(&rows[1], &first) && first.root.prev_sibling().as_ref() == Some(rows[0].root.upcast_ref()));
            assert_eq!((first.buttons.borrow()[0].clone(), pause.tooltip_text().unwrap().as_str(), first.bar.fraction()), (pause.clone(), "Resume", 0.5));
        }
        // The strip shows what runs, and takes no room without it.
        p.strip.set_on(true);
        p.strip.set(&state);
        assert!(p.strip.root.get_visible());
        p.strip.set(&State { shell: Shell::On, past: vec![Past { id: 9, name: "c".into(), uri: None, size: 0, at: 7, there: false }], ..State::default() });
        assert!(!p.strip.root.get_visible());
        p.back();
        assert!(!p.center.root.get_visible() && p.location().path() == Some(dir.clone()) && p.dir.file().is_some());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
