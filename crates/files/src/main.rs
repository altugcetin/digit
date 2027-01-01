mod ark;
mod art;
mod audio;
mod fx;
mod info;
mod listing;
mod look;
mod moved;
mod ops;
mod pane;
mod popup;
mod search;
mod side;
mod tabs;
mod thumbs;
mod tools;
mod unpack;
mod wallpaper;

/// Runs the test `name` in a process of its own, and says whether this is that process. GTK
/// belongs to one thread and tests run on many, so each one that starts GTK does it alone.
#[cfg(test)]
fn alone(name: &str) -> bool {
    const MARK: &str = "DIGIT_TEST_ALONE";
    if std::env::var(MARK).is_ok_and(|v| v == name) {
        return true;
    }
    let out = std::process::Command::new(std::env::current_exe().unwrap()).args(["--exact", name, "--nocapture"]).env(MARK, name).output().unwrap();
    assert!(out.status.success(), "{}\n{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    false
}

use gtk::{gdk, gio, glib, pango, prelude::*};
use pane::{Pane, View};
use std::cell::{Cell, RefCell};
use std::ffi::OsString;
use std::rc::Rc;

pub const APP_ID: &str = "dev.digit.Files";

struct Tab {
    pane: Rc<Pane>,
    title: gtk::Label,
    label: gtk::Box,
}

/// One side of the window: its own row of tabs. Split view shows two of these.
struct Column {
    root: gtk::Box,
    strip: tabs::Strip,
    pages: gtk::Stack,
    /// Which of `tabs` is open.
    at: Cell<usize>,
    tabs: RefCell<Vec<Rc<Tab>>>,
}

struct Files {
    window: gtk::ApplicationWindow,
    split: gtk::Paned,
    columns: RefCell<Vec<Rc<Column>>>,
    current: Cell<usize>,
    crumbs: gtk::Box,
    path_stack: gtk::Stack,
    path_entry: gtk::Entry,
    search: gtk::SearchEntry,
    back: gtk::Button,
    forward: gtk::Button,
    up: gtk::Button,
    view_btn: gtk::Button,
    side: Rc<side::Side>,
    side_rev: gtk::Revealer,
    /// The sidebar was closed because the window got narrow, so it opens again when it widens.
    side_auto: Cell<bool>,
    /// Likewise for the info panel.
    info_auto: Cell<bool>,
    /// A narrow window shows search as this button until it's used.
    search_btn: gtk::Button,
    info: Rc<info::Info>,
    info_rev: gtk::Revealer,
    jobs: gtk::Box,
    jobs_rev: gtk::Revealer,
    toast: gtk::Label,
    toast_rev: gtk::Revealer,
    toast_gen: Cell<u32>,
    overlay: gtk::Overlay,
    trash_bar: gtk::Revealer,
    hold: RefCell<Option<gio::ApplicationHoldGuard>>,
}

thread_local! {
    static FILES: RefCell<Option<Rc<Files>>> = const { RefCell::new(None) };
    static WINDOWS: RefCell<Vec<Rc<Files>>> = const { RefCell::new(Vec::new()) };
    static LAST_FOCUSED: RefCell<std::rc::Weak<Files>> = const { RefCell::new(std::rc::Weak::new()) };
}

fn files() -> Option<Rc<Files>> {
    FILES.with(|f| f.borrow().clone())
}

pub fn window() -> Option<gtk::Window> {
    files().map(|f| f.window.clone().upcast())
}

fn column() -> Option<Rc<Column>> {
    let f = files()?;
    let columns = f.columns.borrow();
    columns.get(f.current.get()).or_else(|| columns.first()).cloned()
}

impl Column {
    fn tab(&self) -> Option<Rc<Tab>> {
        self.tabs.borrow().get(self.at.get()).cloned()
    }

    /// Opens the tab at `i`, its folder coming in from the side it's on.
    fn open(&self, i: usize) {
        let Some(t) = self.tabs.borrow().get(i).cloned() else { return };
        let was = self.at.replace(i);
        self.pages.set_transition_type(if i >= was { gtk::StackTransitionType::SlideLeft } else { gtk::StackTransitionType::SlideRight });
        self.pages.set_visible_child(&t.pane.root);
        self.strip.show_tab(&t.label);
    }
}

fn tab() -> Option<Rc<Tab>> {
    column()?.tab()
}

pub fn active() -> Option<Rc<Pane>> {
    tab().map(|t| t.pane.clone())
}

fn other() -> Option<Rc<Pane>> {
    let f = files()?;
    let columns = f.columns.borrow();
    if columns.len() < 2 {
        return None;
    }
    columns.get(1 - f.current.get().min(1))?.tab().map(|t| t.pane.clone())
}

const SIDE_HIDE: f64 = 640.0;
const SIDE_SHOW: f64 = 720.0;
const INFO_HIDE: f64 = 820.0;
const INFO_SHOW: f64 = 900.0;
const SEARCH_FOLD: f64 = 620.0;

/// Fits the window's content to its width once it's laid out: list columns give way first, then
/// the sidebar closes, so a narrow window never cuts the view off.
fn fit_later(f: &Rc<Files>) {
    let weak = Rc::downgrade(f);
    glib::idle_add_local_once(move || {
        if let Some(f) = weak.upgrade() {
            fit(&f);
        }
    });
}

fn fit(f: &Rc<Files>) {
    let (w, _) = f.window.default_size();
    let w = if w > 1 { w as f64 } else { f.window.width() as f64 };
    if w <= 1.0 {
        return;
    }
    if w < SIDE_HIDE && f.side_rev.reveals_child() {
        f.side_rev.set_reveal_child(false);
        f.side_auto.set(true);
    } else if w >= SIDE_SHOW && f.side_auto.get() {
        f.side_auto.set(false);
        f.side_rev.set_reveal_child(true);
    }
    if w < INFO_HIDE && f.info_rev.reveals_child() {
        f.info_rev.set_reveal_child(false);
        f.info_auto.set(true);
    } else if w >= INFO_SHOW && f.info_auto.get() {
        f.info_auto.set(false);
        f.info_rev.set_reveal_child(true);
    }
    // Search folds into a button while the window is narrow, unless it's in use.
    let used = !f.search.text().is_empty() || f.search.has_focus() || f.search.focus_child().is_some();
    let fold = w < SEARCH_FOLD && !used;
    f.search.set_visible(!fold);
    f.search_btn.set_visible(fold);
    let side = if f.side_rev.reveals_child() { f.side_rev.width().max(SIDE_RANGE.0 as i32) as f64 } else { 0.0 };
    let info = if f.info_rev.reveals_child() { f.info_rev.width().max(260) as f64 } else { 0.0 };
    let columns = f.columns.borrow();
    let each = (w - side - info) / columns.len().max(1) as f64;
    for c in columns.iter() {
        for t in c.tabs.borrow().iter() {
            t.pane.fit_columns(each);
        }
    }
}

fn panes() -> Vec<Rc<Pane>> {
    let Some(f) = files() else { return Vec::new() };
    f.columns.borrow().iter().flat_map(|c| c.tabs.borrow().iter().map(|t| t.pane.clone()).collect::<Vec<_>>()).collect()
}

pub fn toast(msg: &str) {
    let Some(f) = files() else { return };
    f.toast.set_text(msg);
    f.toast_rev.set_reveal_child(true);
    let g = f.toast_gen.get() + 1;
    f.toast_gen.set(g);
    glib::timeout_add_local_once(std::time::Duration::from_millis(3200), move || {
        if let Some(f) = files() {
            if f.toast_gen.get() == g {
                f.toast_rev.set_reveal_child(false);
            }
        }
    });
}

pub fn jobs_row(label: &str, cancel: &gio::Cancellable) -> (gtk::Box, gtk::ProgressBar, gtk::Label) {
    let row = gtk::Box::new(gtk::Orientation::Horizontal, 12);
    row.add_css_class("job");
    let col = gtk::Box::new(gtk::Orientation::Vertical, 4);
    col.set_hexpand(true);
    let top = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    top.append(&kit::ui::text(label, "name"));
    let now = kit::ui::text("", "sub");
    now.set_ellipsize(pango::EllipsizeMode::Middle);
    now.set_hexpand(true);
    top.append(&now);
    col.append(&top);
    let bar = gtk::ProgressBar::new();
    col.append(&bar);
    row.append(&col);
    let stop = kit::app::control("close", "");
    stop.set_tooltip_text(Some("Cancel"));
    let c = cancel.clone();
    stop.connect_clicked(move |_| c.cancel());
    row.append(&stop);
    if let Some(f) = files() {
        f.jobs.append(&row);
        f.jobs_rev.set_reveal_child(true);
    }
    (row, bar, now)
}

pub fn jobs_done(row: &gtk::Box) {
    let Some(f) = files() else { return };
    f.jobs.remove(row);
    if f.jobs.first_child().is_none() {
        f.jobs_rev.set_reveal_child(false);
    }
}

pub fn refresh_all() {
    for p in panes() {
        if !p.location().is_native() && !ops::is_trash(&p.location()) {
            p.refresh();
        }
    }
}

/// Shows the icons `dirs` were given, read again.
pub fn refresh_icons(dirs: Vec<gio::File>) {
    glib::spawn_future_local(async move {
        let paths: Vec<(gio::File, std::path::PathBuf)> = dirs.into_iter().filter(|f| f.is_native()).filter_map(|f| f.path().map(|p| (f, p))).collect();
        let Ok(dirs) = gio::spawn_blocking(move || paths.into_iter().map(|(f, p)| (f, kit::foldericon::read(&p))).collect::<Vec<_>>()).await else { return };
        for p in panes() {
            p.give(&dirs);
        }
        art::refresh_given();
    });
}

pub fn set_cut(uris: Vec<String>) {
    for p in panes() {
        *p.cut.borrow_mut() = uris.clone();
        p.redraw_items();
    }
}

pub fn select_later(file: &gio::File) {
    let Some(p) = active() else { return };
    let (Some(parent), Some(name)) = (file.parent(), file.basename()) else { return };
    if parent.equal(&p.location()) {
        if let Some(n) = name.to_str() {
            p.select_name(n);
        }
    }
}

/// Renames `file` in place once it shows up in the active pane (a folder just created).
pub fn rename_later(file: &gio::File) {
    let Some(p) = active() else { return };
    let (Some(parent), Some(name)) = (file.parent(), file.basename()) else { return };
    if parent.equal(&p.location()) && let Some(n) = name.to_str() {
        p.rename_when_listed(n);
    }
}

/// Goes to a place picked in the sidebar.
pub fn go(file: &gio::File) {
    if let Some(p) = active() {
        p.go(file, true);
        p.focus();
    }
}

pub fn rebuild_side() {
    if let Some(f) = files() {
        f.side.build();
    }
}

pub fn overlay_add(w: &gtk::Box) {
    if let Some(f) = files() {
        f.overlay.add_overlay(w);
    }
}

pub fn overlay_remove(w: &gtk::Box) {
    if let Some(f) = files() {
        f.overlay.remove_overlay(w);
        if let Some(p) = active() {
            p.focus();
        }
    }
}

pub fn focus_pane(p: &Rc<Pane>) {
    let owner = WINDOWS.with(|s| s.borrow().iter().find(|f| f.columns.borrow().iter().any(|c| c.tabs.borrow().iter().any(|t| Rc::ptr_eq(&t.pane, p)))).cloned());
    let Some(f) = owner else { return };
    FILES.with(|s| *s.borrow_mut() = Some(f.clone()));
    let i = f.columns.borrow().iter().position(|c| c.tabs.borrow().iter().any(|t| Rc::ptr_eq(&t.pane, p)));
    if let Some(i) = i {
        if f.current.get() != i {
            f.current.set(i);
            mark_focus();
            sync();
        }
    }
}

/// In split view the side being worked in gets an outline.
fn mark_focus() {
    let Some(f) = files() else { return };
    let split = f.columns.borrow().len() > 1;
    for (i, c) in f.columns.borrow().iter().enumerate() {
        for t in c.tabs.borrow().iter() {
            if split && i == f.current.get() {
                t.pane.root.add_css_class("focused");
            } else {
                t.pane.root.remove_css_class("focused");
            }
        }
    }
}

pub fn location_changed(p: &Rc<Pane>) {
    let Some(f) = files() else { return };
    for c in f.columns.borrow().iter() {
        for t in c.tabs.borrow().iter().filter(|t| Rc::ptr_eq(&t.pane, p)) {
            t.title.set_text(&title_of(&p.location()));
        }
    }
    if active().is_some_and(|a| Rc::ptr_eq(&a, p)) {
        sync_as(true);
    }
}

pub fn selection_changed(p: &Rc<Pane>) {
    if !active().is_some_and(|a| Rc::ptr_eq(&a, p)) {
        return;
    }
    if let Some(f) = files() {
        if f.info_rev.reveals_child() {
            f.info.show(&p.selected(), &p.location());
        }
    }
    look::update();
}

fn title_of(f: &gio::File) -> String {
    if f.path().is_some_and(|p| p == glib::home_dir()) {
        return "Home".into();
    }
    f.query_info("standard::display-name", gio::FileQueryInfoFlags::NONE, None::<&gio::Cancellable>)
        .map(|i| i.display_name().to_string())
        .unwrap_or_else(|_| f.basename().map(|b| b.to_string_lossy().into_owned()).unwrap_or_else(|| f.uri().to_string()))
}

fn sync() {
    sync_as(false);
}

/// Brings the window up to date with the pane in use; `went` when that pane went to another
/// folder, which shows in the path.
fn sync_as(went: bool) {
    let (Some(f), Some(p)) = (files(), active()) else { return };
    f.back.set_sensitive(p.can_back());
    f.forward.set_sensitive(p.can_forward());
    f.up.set_sensitive(p.location().parent().is_some());
    let (glyph, name) = match next_view(p.view()) {
        View::Grid => ("grid_view", "Grid"),
        View::List => ("view_list", "List"),
    };
    f.view_btn.set_child(Some(&kit::ui::sym(glyph)));
    f.view_btn.set_tooltip_text(Some(&format!("{name} (Ctrl+1, Ctrl+2)")));
    crumbs(&f, &p.location(), went);
    f.side.mark(&p.location());
    let trash = ops::pane_of_trash(&p);
    // Shown only in Trash: even folded away, its row would keep the window from getting narrow.
    f.trash_bar.set_visible(trash);
    f.trash_bar.set_reveal_child(trash);
    if f.info_rev.reveals_child() {
        f.info.show(&p.selected(), &p.location());
    }
    if f.search.text().to_lowercase() != p.query() {
        f.search.set_text(&p.query());
    }
    f.window.set_title(Some(&title_of(&p.location())));
    if let Some(a) = f.window.lookup_action("hidden").and_downcast::<gio::SimpleAction>() {
        a.set_state(&p.hidden().to_variant());
    }
}

fn crumbs(f: &Files, loc: &gio::File, went: bool) {
    let home = gio::File::for_path(glib::home_dir());
    let mut chain = Vec::new();
    let mut cur = Some(loc.clone());
    while let Some(c) = cur {
        let stop = c.equal(&home);
        chain.push(c.clone());
        if stop {
            break;
        }
        cur = c.parent();
    }
    chain.reverse();
    // How much of the path stays: what goes drifts off, and what's new drifts in.
    const CHAIN: &str = "digit-chain";
    let uris: Vec<String> = chain.iter().map(|c| c.uri().to_string()).collect();
    let was = kit::tag::get::<Vec<String>>(&f.crumbs, CHAIN).unwrap_or_default();
    let same = was.iter().zip(&uris).take_while(|(a, b)| a == b).count();
    let moves = went && fx::folders() && !was.is_empty();
    if moves && let Some(layer) = kit::tag::get::<fx::Canvas>(&f.crumbs, "digit-fx") {
        // Each folder but the first has a chevron before it.
        let going: Vec<gtk::Widget> = std::iter::successors(f.crumbs.first_child(), |w| w.next_sibling()).skip((2 * same).saturating_sub(1)).collect();
        fx::drop_off(&layer, &going);
    }
    kit::tag::set(&f.crumbs, CHAIN, uris);
    kit::ui::clear(&f.crumbs);
    let last = chain.len().saturating_sub(1);
    for (i, c) in chain.iter().enumerate() {
        if i > 0 {
            let s = kit::ui::sym("chevron_right");
            s.add_css_class("crumb-sep");
            if moves && i >= same {
                s.add_css_class("arriving");
            }
            f.crumbs.append(&s);
        }
        let label = if c.equal(&home) {
            "Home".to_string()
        } else if c.path().is_some_and(|p| p == std::path::Path::new("/")) {
            "Computer".to_string()
        } else {
            title_of(c)
        };
        let b = gtk::Button::with_label(&label);
        b.add_css_class("crumb");
        if i == last {
            b.add_css_class("here");
        }
        if moves && i >= same {
            b.add_css_class("arriving");
        }
        let target = c.clone();
        b.connect_clicked(move |_| go(&target));
        let drop = gtk::DropTarget::new(gdk::FileList::static_type(), gdk::DragAction::COPY | gdk::DragAction::MOVE);
        let dest = c.clone();
        drop.connect_drop(move |t, v, _, _| {
            let Ok(list) = v.get::<gdk::FileList>() else { return false };
            ops::dropped(list.files(), &dest, t.current_event_state().contains(gdk::ModifierType::CONTROL_MASK) || kit::drag::keeps(t.current_drop()));
            true
        });
        b.add_controller(drop);
        let dest = c.clone();
        b.add_controller(ark::target(move || Some(dest.clone())));
        f.crumbs.append(&b);
    }
    f.path_stack.set_visible_child_name("crumbs");
}

fn edit_path() {
    let (Some(f), Some(p)) = (files(), active()) else { return };
    let loc = p.location();
    let text = match loc.path() {
        Some(path) => {
            let s = path.to_string_lossy().into_owned();
            let home = glib::home_dir().to_string_lossy().into_owned();
            if s == home { "~/".to_string() } else if let Some(r) = s.strip_prefix(&format!("{home}/")) { format!("~/{r}/") } else { format!("{s}/").replace("//", "/") }
        }
        None => loc.uri().to_string(),
    };
    f.path_entry.set_text(&text);
    f.path_stack.set_visible_child_name("entry");
    f.path_entry.grab_focus();
    f.path_entry.set_position(-1);
}

fn resolve(text: &str) -> Option<gio::File> {
    let t = text.trim();
    if t.is_empty() {
        return None;
    }
    if t.contains("://") || t.starts_with("trash:") || t.starts_with("recent:") {
        return Some(gio::File::for_uri(t));
    }
    let path = kit::prefs::home(t);
    if path.is_absolute() {
        return Some(gio::File::for_path(path));
    }
    active().map(|p| p.location().resolve_relative_path(t))
}

fn complete() {
    let Some(f) = files() else { return };
    let text = f.path_entry.text().to_string();
    let (dir, part) = match text.rfind('/') {
        Some(i) => (text[..=i].to_string(), text[i + 1..].to_string()),
        None => return,
    };
    let Some(d) = resolve(&dir).and_then(|d| d.path()) else { return };
    let Ok(read) = std::fs::read_dir(d) else { return };
    let mut hits: Vec<String> = read.flatten().filter(|e| e.file_type().is_ok_and(|t| t.is_dir())).map(|e| e.file_name().to_string_lossy().into_owned()).filter(|n| n.starts_with(&part) && (part.starts_with('.') || !n.starts_with('.'))).collect();
    hits.sort();
    let Some(first) = hits.first().cloned() else { return };
    let common = hits.iter().fold(first.clone(), |acc, h| acc.chars().zip(h.chars()).take_while(|(a, b)| a == b).map(|(a, _)| a).collect());
    let done = if hits.len() == 1 { format!("{dir}{first}/") } else { format!("{dir}{common}") };
    f.path_entry.set_text(&done);
    f.path_entry.set_position(-1);
}

pub fn new_tab(file: &gio::File) {
    if let Some(c) = column() {
        add_tab(&c, file);
    }
    if let Some(f) = files() {
        fit_later(&f);
    }
}

fn add_tab(c: &Rc<Column>, file: &gio::File) {
    let pane = Pane::new(file);
    let label = gtk::Box::builder().orientation(gtk::Orientation::Horizontal).spacing(6).css_name("tab").accessible_role(gtk::AccessibleRole::Tab).build();
    let title = kit::ui::text(&title_of(file), "");
    title.set_ellipsize(pango::EllipsizeMode::End);
    title.set_hexpand(true);
    label.append(&title);
    let x = kit::app::control("close", "");
    x.add_css_class("tab-close");
    label.append(&x);
    let page = pane.root.clone().upcast::<gtk::Widget>();
    x.connect_clicked(move |_| close_tab(&page));
    c.tabs.borrow_mut().push(Rc::new(Tab { pane: pane.clone(), title, label: label.clone() }));
    c.pages.add_child(&pane.root);
    c.strip.add(&label);
    c.open(c.tabs.borrow().len() - 1);
    pane.focus();
    focus_pane(&pane);
    mark_focus();
    sync();
}

fn close_tab(page: &gtk::Widget) {
    let Some(f) = files() else { return };
    let place = |c: &Rc<Column>| c.tabs.borrow().iter().position(|t| t.pane.root.upcast_ref::<gtk::Widget>() == page);
    let Some((c, i)) = f.columns.borrow().iter().find_map(|c| Some((c.clone(), place(c)?))) else { return };
    if c.tabs.borrow().len() <= 1 {
        if f.columns.borrow().len() > 1 {
            close_column(&c);
        } else {
            f.window.close();
        }
        return;
    }
    let gone = c.tabs.borrow_mut().remove(i);
    let here = c.at.get();
    if i == here {
        // The next one takes over, or the one before the last.
        let next = i.min(c.tabs.borrow().len() - 1);
        c.at.set(if next < i { i } else { 0 });
        c.open(next);
        pick(&c);
    } else if i < here {
        c.at.set(here - 1);
    }
    c.strip.remove(&gone.label);
    // Its folder goes once it has slid away.
    let (pages, root) = (c.pages.clone(), gone.pane.root.clone());
    let wait = if kit::motion::reduced() || i != here { 0 } else { kit::motion::paced(tabs::MOVE_MS) as u64 + 40 };
    glib::timeout_add_local_once(std::time::Duration::from_millis(wait), move || pages.remove(&root));
    kit::app::trim_later(800);
    sync();
}

/// The folder open in `c` becomes the one worked in.
fn pick(c: &Rc<Column>) {
    let Some(t) = c.tab() else { return };
    t.pane.focus();
    focus_pane(&t.pane);
    sync();
}

fn new_column() -> Rc<Column> {
    let pages = gtk::Stack::new();
    pages.set_transition_duration(kit::motion::paced(tabs::MOVE_MS) as u32);
    pages.set_hexpand(true);
    pages.set_vexpand(true);
    let root = gtk::Box::new(gtk::Orientation::Vertical, 0);
    Rc::new_cyclic(|weak: &std::rc::Weak<Column>| {
        let (open, close, order) = (weak.clone(), weak.clone(), weak.clone());
        let strip = tabs::Strip::new(
            move |i| {
                let Some(c) = open.upgrade() else { return };
                c.open(i);
                pick(&c);
            },
            move |i| {
                let page = close.upgrade().and_then(|c| c.tabs.borrow().get(i).map(|t| t.pane.root.clone()));
                if let Some(page) = page { close_tab(page.upcast_ref()); }
            },
            move |(from, to)| {
                let Some(c) = order.upgrade() else { return };
                let open = c.tab();
                let mut tabs = c.tabs.borrow_mut();
                let t = tabs.remove(from);
                tabs.insert(to, t);
                if let Some(i) = open.and_then(|o| tabs.iter().position(|t| Rc::ptr_eq(t, &o))) { c.at.set(i); }
            },
        );
        root.append(&strip);
        root.append(&pages);
        Column { root, strip, pages, at: Cell::new(0), tabs: RefCell::new(Vec::new()) }
    })
}

/// Slides the split's divider from `from` to `to` (in px), then runs `done`.
fn slide_split(split: &gtk::Paned, from: i32, to: i32, opening: bool, done: impl FnOnce() + 'static) {
    use kit::motion::Tween;
    let now = glib::monotonic_time();
    let mut t = Tween::still(from as f64);
    if opening {
        t.go(to as f64, now, 340, kit::motion::SETTLE);
    } else {
        t.go(to as f64, now, 220, kit::motion::LEAVE);
    }
    // Let the side that comes and goes shrink to nothing while it slides.
    split.set_shrink_end_child(true);
    split.set_position(from);
    let end = split.end_child();
    let done = Cell::new(Some(done));
    split.add_tick_callback(move |split, clock| {
        let now = clock.frame_time();
        let at = t.value(now);
        split.set_position(at.round() as i32);
        let span = (from - to).abs().max(1) as f64;
        let shown = if opening { (from as f64 - at) / span } else { (at - to as f64).abs() / span };
        if let Some(e) = &end {
            e.set_opacity(if opening { shown.clamp(0.0, 1.0) } else { (1.0 - shown).clamp(0.0, 1.0) });
        }
        if !t.settled(now) {
            return glib::ControlFlow::Continue;
        }
        split.set_shrink_end_child(false);
        if let Some(e) = &end {
            e.set_opacity(1.0);
        }
        if let Some(f) = done.take() {
            f();
        }
        glib::ControlFlow::Break
    });
}

fn close_column(c: &Rc<Column>) {
    let Some(f) = files() else { return };
    // Closing the right side slides it away first; the left one hands its place over at once.
    let right = f.columns.borrow().get(1).is_some_and(|x| Rc::ptr_eq(x, c));
    let w = f.split.width();
    if right && w > 0 && f.split.end_child().is_some() {
        let c = c.clone();
        slide_split(&f.split, f.split.position(), w, false, move || remove_column(&c));
        return;
    }
    remove_column(c);
}

fn remove_column(c: &Rc<Column>) {
    let Some(f) = files() else { return };
    let Some(i) = f.columns.borrow().iter().position(|x| Rc::ptr_eq(x, c)) else { return };
    f.columns.borrow_mut().remove(i);
    let keep = f.columns.borrow().first().cloned();
    if let Some(keep) = keep {
        f.split.set_end_child(None::<&gtk::Widget>);
        f.split.set_start_child(Some(&keep.root));
    }
    f.current.set(0);
    mark_focus();
    if let Some(p) = active() {
        p.focus();
    }
    kit::app::trim_later(800);
    sync();
}

fn toggle_split() {
    let Some(f) = files() else { return };
    let right = f.columns.borrow().get(1).cloned();
    if let Some(right) = right {
        close_column(&right);
        fit_later(&f);
        return;
    }
    let loc = active().map(|p| p.location()).unwrap_or_else(|| gio::File::for_path(glib::home_dir()));
    let c = new_column();
    f.split.set_end_child(Some(&c.root));
    let w = f.split.width();
    if w > 0 {
        slide_split(&f.split, w, w / 2, true, || {});
    }
    f.columns.borrow_mut().push(c.clone());
    f.current.set(1);
    add_tab(&c, &loc);
    fit_later(&f);
}

/// Ctrl+Tab and Ctrl+Shift+Tab walk the tabs of the side being worked in.
fn cycle_tab(by: i32) {
    let Some(c) = column() else { return };
    let n = c.tabs.borrow().len() as i32;
    if n < 2 {
        return;
    }
    c.open((c.at.get() as i32 + by).rem_euclid(n) as usize);
    pick(&c);
}

fn toggle_info() {
    let Some(f) = files() else { return };
    let on = !f.info_rev.reveals_child();
    f.info_auto.set(false);
    f.info_rev.set_reveal_child(on);
    fit_later(&f);
    let _ = kit::prefs::set("files_info", toml::Value::Boolean(on));
    if on {
        if let Some(p) = active() {
            f.info.show(&p.selected(), &p.location());
        }
    }
}

fn in_view() -> bool {
    let Some(f) = files() else { return false };
    let Some(focus) = gtk::prelude::GtkWindowExt::focus(&f.window) else { return true };
    !(focus.is::<gtk::Text>() || focus.ancestor(gtk::Entry::static_type()).is_some() || focus.ancestor(gtk::SearchEntry::static_type()).is_some() || focus.is::<gtk::TextView>())
}

/// Hands an editing key the window's shortcuts caught back to the focused text field:
/// `name` is one of its actions, such as `clipboard.paste`.
fn to_field(name: &str) {
    if let Some(focus) = files().and_then(|f| gtk::prelude::GtkWindowExt::focus(&f.window))
        && (focus.is::<gtk::Text>() || focus.is::<gtk::TextView>())
    {
        let _ = focus.activate_action(name, None);
    }
}

/// Delete in a text field: the selection, or the character after the cursor.
fn delete_in_field() {
    if let Some(focus) = files().and_then(|f| gtk::prelude::GtkWindowExt::focus(&f.window))
        && (focus.is::<gtk::Text>() || focus.is::<gtk::TextView>())
    {
        focus.emit_by_name::<()>("delete-from-cursor", &[&gtk::DeleteType::Chars, &1i32]);
    }
}

fn action(window: &gtk::ApplicationWindow, name: &str, f: impl Fn() + 'static) {
    let a = gio::SimpleAction::new(name, None);
    a.connect_activate(move |_, _| f());
    window.add_action(&a);
}

fn actions(window: &gtk::ApplicationWindow) {
    action(window, "back", || active().inspect(|p| p.back()).map(|_| ()).unwrap_or(()));
    action(window, "forward", || active().inspect(|p| p.forward()).map(|_| ()).unwrap_or(()));
    action(window, "up", || active().inspect(|p| p.up()).map(|_| ()).unwrap_or(()));
    action(window, "home", || go(&gio::File::for_path(glib::home_dir())));
    action(window, "new-tab", || new_tab(&active().map(|p| p.location()).unwrap_or_else(|| gio::File::for_path(glib::home_dir()))));
    action(window, "new-window", || {
        let here = active().map(|p| p.location()).unwrap_or_else(|| gio::File::for_path(glib::home_dir()));
        let exe = std::path::PathBuf::from("/proc/self/exe");
        let arg = here.path().map(|p| p.into_os_string()).unwrap_or_else(|| here.uri().to_string().into());
        let _ = gio::Subprocess::newv(&[exe.as_os_str(), arg.as_os_str()], gio::SubprocessFlags::NONE);
    });
    action(window, "close-tab", || {
        if let Some(t) = tab() {
            close_tab(t.pane.root.upcast_ref());
        }
    });
    action(window, "split", toggle_split);
    action(window, "info", toggle_info);
    action(window, "sidebar", || {
        if let Some(f) = files() {
            f.side_auto.set(false);
            f.side_rev.set_reveal_child(!f.side_rev.reveals_child());
            fit_later(&f);
        }
    });
    action(window, "location", edit_path);
    action(window, "search", || {
        if let Some(f) = files() {
            f.search.set_visible(true);
            f.search_btn.set_visible(false);
            f.search.grab_focus();
        }
    });
    action(window, "view-grid", || set_view(View::Grid));
    action(window, "view-list", || set_view(View::List));
    action(window, "view-toggle", || set_view(next_view(active().map_or(View::Grid, |p| p.view()))));
    action(window, "zoom-in", || active().inspect(|p| p.zoom_by(1)).map(|_| ()).unwrap_or(()));
    action(window, "zoom-out", || active().inspect(|p| p.zoom_by(-1)).map(|_| ()).unwrap_or(()));
    action(window, "reload", || active().inspect(|p| p.refresh()).map(|_| ()).unwrap_or(()));
    action(window, "open", || {
        if in_view() {
            if let Some(p) = active() {
                p.open_selected();
            }
        }
    });
    action(window, "open-with", || {
        if let Some(p) = active() {
            ops::open_with(p.selected().into_iter().filter(|i| !pane::is_dir(i)).collect());
        }
    });
    let wallpaper = gio::SimpleAction::new("set-wallpaper", Some(glib::VariantTy::STRING));
    wallpaper.connect_activate(|_, target| {
        if let Some(path) = target.and_then(glib::Variant::str) {
            wallpaper::set(path.to_owned());
        }
    });
    window.add_action(&wallpaper);
    action(window, "open-tab", || {
        if let Some(p) = active() {
            for i in p.selected().iter().filter(|i| pane::is_dir(i)) {
                if let Some(f) = pane::target_of(i) {
                    new_tab(&f);
                }
            }
        }
    });
    action(window, "copy", || {
        if !in_view() {
            to_field("clipboard.copy");
        } else if let Some(p) = active() {
            ops::clip(&p.selected_files(), false);
        }
    });
    action(window, "cut", || {
        if !in_view() {
            to_field("clipboard.cut");
        } else if let Some(p) = active() {
            ops::clip(&p.selected_files(), true);
        }
    });
    action(window, "paste", || {
        if !in_view() {
            to_field("clipboard.paste");
        } else if let Some(p) = active() {
            ops::paste(p.location());
        }
    });
    action(window, "paste-into", || {
        if let Some(p) = active() {
            let dest = match p.selected().as_slice() {
                [one] if pane::is_dir(one) => pane::target_of(one).unwrap_or(p.location()),
                _ => p.location(),
            };
            ops::paste(dest);
        }
    });
    action(window, "copy-path", || {
        if let Some(p) = active() {
            let files = p.selected_files();
            ops::copy_paths(if files.is_empty() { std::slice::from_ref(&*Box::leak(Box::new(p.location()))) } else { &files });
        }
    });
    action(window, "select-all", || {
        if in_view() {
            if let Some(p) = active() {
                p.sel.select_all();
            }
        }
    });
    action(window, "trash", || {
        if !in_view() {
            delete_in_field();
        } else if let Some(p) = active() {
            if ops::pane_of_trash(&p) {
                ops::delete(p.selected_files());
            } else {
                ops::trash(p.selected_files());
            }
        }
    });
    action(window, "delete", || {
        // Shift+Delete cuts in a text field.
        if !in_view() {
            to_field("clipboard.cut");
        } else if let Some(p) = active() {
            ops::delete(p.selected_files());
        }
    });
    action(window, "restore", || {
        if let Some(p) = active() {
            ops::restore(p.selected());
        }
    });
    action(window, "empty-trash", ops::empty_trash);
    action(window, "rename", || {
        if !in_view() {
            return;
        }
        let Some(p) = active() else { return };
        let picked = p.selected();
        match picked.len() {
            0 => {}
            1 => p.start_rename(picked[0].clone()),
            _ => ops::batch_rename(picked),
        }
    });
    action(window, "duplicate", || {
        if let Some(p) = active() {
            ops::run("Duplicating", ops::Plan::Copy(p.selected_files(), p.location()));
        }
    });
    action(window, "new-folder", || {
        if let Some(p) = active() {
            ops::new_folder(p.location());
        }
    });
    for (name, each) in [("compress", false), ("compress-each", true)] {
        let a = gio::SimpleAction::new(name, Some(glib::VariantTy::STRING));
        a.connect_activate(move |_, v| {
            let ext = v.and_then(|v| v.get::<String>()).unwrap_or_default();
            if let Some(p) = active() {
                ops::compress(p.selected_files(), &ext, each);
            }
        });
        window.add_action(&a);
    }
    action(window, "install", || {
        if let Some(p) = active()
            && let [info] = p.selected().as_slice()
            && ops::installable(info)
            && let Some(f) = pane::file_of(info)
        {
            ops::install(&f);
        }
    });
    action(window, "extract", || {
        if let Some(p) = active() {
            unpack::extract(p.selected().iter().filter(|i| ops::archive(i)).filter_map(pane::file_of).collect());
        }
    });
    action(window, "undo", || {
        if in_view() {
            ops::undo();
        } else {
            to_field("text.undo");
        }
    });
    action(window, "terminal", || {
        if let Some(p) = active() {
            let here = match p.selected().as_slice() {
                [one] if pane::is_dir(one) => pane::target_of(one).unwrap_or(p.location()),
                _ => p.location(),
            };
            ops::terminal(&here);
        }
    });
    action(window, "bookmark", || {
        if let Some(p) = active() {
            let target = match p.selected().as_slice() {
                [one] if pane::is_dir(one) => pane::target_of(one).unwrap_or(p.location()),
                _ => p.location(),
            };
            side::toggle_bookmark(&target);
        }
    });
    action(window, "look", look::toggle);
    action(window, "send", || {
        if let Some(p) = active() {
            tools::send(p.selected_files());
        }
    });
    action(window, "shrink", || {
        if let Some(p) = active() {
            tools::shrink(p.selected());
        }
    });
    action(window, "cutout", || {
        if let Some(p) = active() {
            tools::cutout(p.selected());
        }
    });
    let convert = gio::SimpleAction::new("convert", Some(glib::VariantTy::STRING));
    convert.connect_activate(|_, v| {
        let (Some(p), Some(ext)) = (active(), v.and_then(|v| v.get::<String>())) else { return };
        tools::convert(p.selected(), &ext);
    });
    window.add_action(&convert);
    action(window, "copy-other", || transfer_other(false));
    action(window, "move-other", || transfer_other(true));
    action(window, "quit", || {
        if let Some(f) = files() {
            f.window.close();
        }
    });
    let hidden = gio::SimpleAction::new_stateful("hidden", None, &kit::prefs::flag(&kit::prefs::read(), "files_hidden", false).to_variant());
    hidden.connect_activate(|a, _| {
        let on = !a.state().and_then(|s| s.get::<bool>()).unwrap_or(false);
        a.set_state(&on.to_variant());
        let _ = kit::prefs::set("files_hidden", toml::Value::Boolean(on));
        for p in panes() {
            p.set_hidden(on);
        }
    });
    window.add_action(&hidden);
    let sort = gio::SimpleAction::new_stateful("sort", Some(glib::VariantTy::STRING), &kit::prefs::text(&kit::prefs::read(), "files_sort", "name").to_variant());
    sort.connect_activate(|a, v| {
        let Some(v) = v.and_then(|v| v.get::<String>()) else { return };
        a.set_state(&v.to_variant());
        let _ = kit::prefs::set("files_sort", toml::Value::String(v.clone()));
        apply_sort(&v);
    });
    window.add_action(&sort);
    let thumbs = gio::SimpleAction::new_stateful("thumbs", Some(glib::VariantTy::STRING), &kit::prefs::text(&kit::prefs::read(), "files_thumbnails", "local").to_variant());
    thumbs.connect_activate(|a, v| {
        let Some(v) = v.and_then(|v| v.get::<String>()) else { return };
        a.set_state(&v.to_variant());
        let _ = kit::prefs::set("files_thumbnails", toml::Value::String(v));
        toast("Thumbnail setting saved");
    });
    window.add_action(&thumbs);
    let newfile = gio::SimpleAction::new("new-file", Some(glib::VariantTy::STRING));
    newfile.connect_activate(|_, v| {
        let Some(p) = active() else { return };
        let t = v.and_then(|v| v.get::<String>()).unwrap_or_default();
        ops::new_file(p.location(), (!t.is_empty()).then(|| std::path::PathBuf::from(t)));
    });
    window.add_action(&newfile);
}

fn transfer_other(moving: bool) {
    let (Some(p), Some(o)) = (active(), other()) else {
        toast("Open a split view first (F3)");
        return;
    };
    let files = p.selected_files();
    if files.is_empty() {
        return;
    }
    if moving {
        ops::run("Moving", ops::Plan::Move(files, o.location()));
    } else {
        ops::run("Copying", ops::Plan::Copy(files, o.location()));
    }
}

fn apply_sort(v: &str) {
    let (col, desc) = match v {
        "size" => (1, true),
        "modified" => (2, true),
        "kind" => (3, false),
        "name-desc" => (0, true),
        _ => (0, false),
    };
    for p in panes() {
        p.sort_by(col, desc);
    }
}

/// The view after `v`, in the order the view button steps through them.
fn next_view(v: View) -> View {
    match v {
        View::Grid => View::List,
        View::List => View::Grid,
    }
}

fn set_view(v: View) {
    if let Some(p) = active() {
        p.set_view(v);
        let name = match v {
            View::Grid => "grid",
            View::List => "list",
        };
        let _ = kit::prefs::set("files_view", toml::Value::String(name.into()));
        p.focus();
        sync();
    }
}

fn accels(app: &gtk::Application) {
    for (a, keys) in [
        ("win.back", &["<Alt>Left", "<Alt>KP_Left"][..]),
        ("win.forward", &["<Alt>Right"]),
        ("win.up", &["<Alt>Up"]),
        ("win.home", &["<Alt>Home"]),
        ("win.new-tab", &["<Control>t"]),
        ("win.new-window", &["<Control>n"]),
        ("win.close-tab", &["<Control>w"]),
        ("win.split", &["F3"]),
        ("win.info", &["<Control>i", "F9"]),
        ("win.sidebar", &["<Control>b"]),
        ("win.location", &["<Control>l"]),
        ("win.search", &["<Control>f"]),
        ("win.view-grid", &["<Control>1"]),
        ("win.view-list", &["<Control>2"]),
        ("win.zoom-in", &["<Control>plus", "<Control>equal", "<Control>KP_Add"]),
        ("win.zoom-out", &["<Control>minus", "<Control>KP_Subtract"]),
        ("win.reload", &["F5", "<Control>r"]),
        ("win.copy", &["<Control>c"]),
        ("win.cut", &["<Control>x"]),
        ("win.paste", &["<Control>v"]),
        ("win.copy-path", &["<Control><Shift>c"]),
        ("win.trash", &["Delete"]),
        ("win.delete", &["<Shift>Delete"]),
        ("win.rename", &["F2"]),
        ("win.new-folder", &["<Control><Shift>n"]),
        ("win.undo", &["<Control>z"]),
        ("win.terminal", &["F4"]),
        ("win.bookmark", &["<Control>d"]),
        ("win.hidden", &["<Control>h"]),
        ("win.open", &["<Control>o"]),
        ("win.copy-other", &["F7"]),
        ("win.move-other", &["F8"]),
        ("win.quit", &["<Control>q"]),
    ] {
        app.set_accels_for_action(a, keys);
    }
}

pub fn menu(p: &Rc<Pane>, at: Option<(f64, f64)>, items: bool) {
    use popup::{act, act_with, danger, sub, Item};
    let mut m: Vec<Item> = Vec::new();
    let trash = ops::pane_of_trash(p);
    let picked = p.selected();
    if items && !picked.is_empty() {
        if trash {
            m.push(act("restore_from_trash", "Restore", "win.restore"));
            m.push(danger("delete_forever", "Delete Permanently", "win.delete"));
        } else {
            if picked.len() == 1 && ops::installable(&picked[0]) {
                m.push(act("install_desktop", "Install", "win.install"));
            }
            m.push(act("open_in_new", "Open", "win.open"));
            if picked.iter().any(|i| !pane::is_dir(i)) {
                m.push(act("apps", "Open With…", "win.open-with"));
            }
            if picked.iter().any(pane::is_dir) {
                m.push(act("tab", "Open in New Tab", "win.open-tab"));
            }
            m.push(act("visibility", "Quick Look", "win.look"));
            if let Some(path) = wallpaper::candidate(&picked) && wallpaper::running() {
                m.push(act_with("wallpaper", "Set as Wallpaper", "win.set-wallpaper", path.to_variant()));
            }
            m.push(Item::Sep);
            m.push(act("content_cut", "Cut", "win.cut"));
            m.push(act("content_copy", "Copy", "win.copy"));
            if picked.len() == 1 && pane::is_dir(&picked[0]) {
                m.push(act("content_paste_go", "Paste Into Folder", "win.paste-into"));
            }
            m.push(act("link", "Copy Path", "win.copy-path"));
            if picked.iter().any(|i| !pane::is_dir(i)) {
                m.push(act("share", "Send to Device…", "win.send"));
            }
            if other().is_some() {
                m.push(act("file_copy", "Copy to Other Pane", "win.copy-other"));
                m.push(act("drive_file_move", "Move to Other Pane", "win.move-other"));
            }
            m.push(Item::Sep);
            m.push(act("edit", if picked.len() > 1 { "Rename Items…" } else { "Rename" }, "win.rename"));
            m.push(act("library_add", "Duplicate", "win.duplicate"));
            // Pick the format here; the archive is made at once and named in place.
            let formats = ops::archive_formats();
            if !formats.is_empty() {
                let mut items: Vec<Item> = formats.iter().map(|(ext, _)| act_with("folder_zip", &format!("To {ext}"), "win.compress", ext.to_variant())).collect();
                if picked.len() > 1 {
                    items.push(Item::Sep);
                    items.extend(formats.iter().map(|(ext, _)| act_with("folder_zip", &format!("Each to {ext}"), "win.compress-each", ext.to_variant())));
                }
                m.push(sub("folder_zip", "Compress", items));
            }
            let conv = tools::targets(&picked);
            if !conv.is_empty() {
                let items = conv.into_iter().map(|(label, ext)| act_with("transform", label, "win.convert", ext.to_variant())).collect();
                m.push(sub("transform", "Convert To", items));
            }
            if tools::shrinkable(&picked) {
                m.push(act("compress", "Make Smaller", "win.shrink"));
            }
            if picked.iter().all(|i| tools::family(i) == tools::Family::Image) {
                m.push(act("auto_fix_high", "Remove Background", "win.cutout"));
            }
            if picked.iter().any(ops::archive) {
                m.push(act("unarchive", "Extract Here", "win.extract"));
            }
            if picked.len() == 1 && pane::is_dir(&picked[0]) {
                m.push(act("bookmark_add", "Add to Sidebar", "win.bookmark"));
                m.push(act("terminal", "Open Terminal Here", "win.terminal"));
            }
            if let Some(dirs) = ops::paintable(&picked) {
                let given: Vec<_> = picked.iter().map(art::given).collect();
                m.push(Item::Sep);
                m.push(Item::Colors {
                    now: given.iter().all(|g| *g == given[0]).then(|| given[0].clone()),
                    pick: Rc::new(move |icon| ops::give_icons(dirs.iter().map(|d| (d.clone(), icon.clone())).collect())),
                });
            }
            m.push(Item::Sep);
            m.push(danger("delete", "Move to Trash", "win.trash"));
            m.push(act("info", "Get Info", "win.info"));
        }
    } else if trash {
        m.push(danger("delete_sweep", "Empty Trash", "win.empty-trash"));
        m.push(act("select_all", "Select All", "win.select-all"));
    } else {
        m.push(act("create_new_folder", "New Folder", "win.new-folder"));
        let mut files = vec![act_with("note_add", "Empty File", "win.new-file", "".to_variant())];
        for t in ops::templates() {
            let label = t.file_stem().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            files.push(act_with("description", &label, "win.new-file", t.to_string_lossy().to_variant()));
        }
        m.push(sub("note_add", "New File", files));
        m.push(act("content_paste", "Paste", "win.paste"));
        m.push(act("select_all", "Select All", "win.select-all"));
        m.push(Item::Sep);
        m.push(act("terminal", "Open Terminal Here", "win.terminal"));
        m.push(act("bookmark_add", "Add to Sidebar", "win.bookmark"));
        m.push(act("visibility", "Show Hidden Files", "win.hidden"));
        let sorts = [("Name", "name"), ("Name, Z to A", "name-desc"), ("Size", "size"), ("Modified", "modified"), ("Kind", "kind")]
            .into_iter()
            .map(|(label, key)| act_with("sort", label, "win.sort", key.to_variant()))
            .collect();
        m.push(sub("sort", "Sort By", sorts));
        m.push(Item::Sep);
        m.push(act("info", "Get Info", "win.info"));
    }
    let (x, y) = at.unwrap_or((p.root.width() as f64 / 2.0, 80.0));
    popup::show(&p.root, x, y, m);
}

fn app_menu() -> Vec<popup::Item> {
    use popup::{Item, act, act_with, sub};
    let sorts = [("sort_by_alpha", "Name", "name"), ("sort_by_alpha", "Name, Z to A", "name-desc"), ("straighten", "Size", "size"), ("schedule", "Modified", "modified"), ("category", "Kind", "kind")];
    let thumbs = [("public", "Everywhere", "all"), ("computer", "This Computer Only", "local"), ("hide_image", "Never", "off")];
    vec![
        act("open_in_new", "New Window", "win.new-window"),
        act("tab", "New Tab", "win.new-tab"),
        act("vertical_split", "Split View", "win.split"),
        act("info", "Info Panel", "win.info"),
        act("side_navigation", "Sidebar", "win.sidebar"),
        Item::Sep,
        act("visibility", "Show Hidden Files", "win.hidden"),
        sub("sort", "Sort By", sorts.iter().map(|(g, l, k)| act_with(g, l, "win.sort", k.to_variant())).collect()),
        sub("image", "Thumbnails", thumbs.iter().map(|(g, l, k)| act_with(g, l, "win.thumbs", k.to_variant())).collect()),
        Item::Sep,
        act("undo", "Undo", "win.undo"),
        act("terminal", "Open Terminal Here", "win.terminal"),
        act("keyboard", "Keyboard Shortcuts", "win.shortcuts"),
    ]
}

fn shortcuts() {
    let (w, body, buttons) = ops::dialog("Keyboard Shortcuts", "");
    let grid = gtk::Grid::new();
    grid.set_column_spacing(24);
    grid.set_row_spacing(6);
    let list = [
        ("Space", "Quick Look"),
        ("Type letters", "Jump to a file"),
        ("Ctrl+F", "Search (subfolders too)"),
        ("Ctrl+L", "Type a path · Tab completes"),
        ("Backspace / Alt+↑", "Parent folder"),
        ("Alt+← / Alt+→", "Back / forward"),
        ("Ctrl+T · Ctrl+W", "New tab · close tab"),
        ("Ctrl+Tab · Ctrl+Shift+Tab", "Next tab · previous tab"),
        ("F3", "Split view"),
        ("F7 · F8", "Copy · move to other pane"),
        ("F2", "Rename (many items: batch)"),
        ("Ctrl+Shift+N", "New folder"),
        ("Ctrl+C · X · V", "Copy · cut · paste (images and text too)"),
        ("Ctrl+Z", "Undo"),
        ("Delete · Shift+Delete", "Trash · delete permanently"),
        ("Ctrl+H", "Hidden files"),
        ("Ctrl+1 · Ctrl+2", "Grid · list"),
        ("Ctrl+scroll · Ctrl+±", "Icon size"),
        ("F4", "Terminal here"),
        ("Ctrl+I", "Info panel"),
        ("Ctrl+D", "Add to sidebar"),
    ];
    for (i, (k, v)) in list.iter().enumerate() {
        let kl = kit::ui::text(k, "badge");
        kl.set_halign(gtk::Align::Start);
        grid.attach(&kl, 0, i as i32, 1, 1);
        grid.attach(&kit::ui::text(v, ""), 1, i as i32, 1, 1);
    }
    body.append(&grid);
    let ok = kit::ui::button("Done", "accent");
    let ww = w.clone();
    ok.connect_clicked(move |_| ww.close());
    buttons.append(&ok);
    w.present();
}

fn header(window: &gtk::ApplicationWindow) -> (gtk::Widget, gtk::Box, gtk::Stack, gtk::Entry, gtk::SearchEntry, [gtk::Button; 6]) {
    let bar = gtk::Box::new(gtk::Orientation::Horizontal, 4);
    bar.add_css_class("topbar");
    let side = kit::app::control("side_navigation", "");
    side.set_action_name(Some("win.sidebar"));
    side.set_tooltip_text(Some("Sidebar (Ctrl+B)"));
    let back = kit::app::control("arrow_back", "");
    back.set_action_name(Some("win.back"));
    let forward = kit::app::control("arrow_forward", "");
    forward.set_action_name(Some("win.forward"));
    let up = kit::app::control("arrow_upward", "");
    up.set_action_name(Some("win.up"));
    back.set_tooltip_text(Some("Back (Alt+←)"));
    forward.set_tooltip_text(Some("Forward (Alt+→)"));
    up.set_tooltip_text(Some("Parent folder (Backspace)"));
    for b in [&side, &back, &forward, &up] {
        bar.append(b);
    }
    let crumbs = gtk::Box::new(gtk::Orientation::Horizontal, 2);
    crumbs.add_css_class("crumbs");
    let cs = gtk::ScrolledWindow::new();
    cs.set_vscrollbar_policy(gtk::PolicyType::Never);
    cs.set_hscrollbar_policy(gtk::PolicyType::External);
    cs.set_child(Some(&crumbs));
    cs.set_hexpand(true);
    let cadj = cs.hadjustment();
    cadj.connect_changed(|a| a.set_value(a.upper() - a.page_size()));
    let click = gtk::GestureClick::new();
    click.connect_released(|g, n, x, y| {
        let Some(w) = g.widget() else { return };
        let on_button = w.pick(x, y, gtk::PickFlags::DEFAULT).is_some_and(|p| p.is::<gtk::Button>() || p.ancestor(gtk::Button::static_type()).is_some());
        if !on_button || n == 2 {
            edit_path();
        }
    });
    cs.add_controller(click);
    let entry = gtk::Entry::new();
    entry.add_css_class("search");
    entry.set_hexpand(true);
    entry.set_placeholder_text(Some("Type a path, ~/, or sftp://host"));
    entry.connect_activate(|e| {
        let text = e.text().to_string();
        let Some(f) = resolve(&text) else { return };
        let ft = f.query_file_type(gio::FileQueryInfoFlags::NONE, None::<&gio::Cancellable>);
        match ft {
            gio::FileType::Directory | gio::FileType::Mountable => go(&f),
            gio::FileType::Unknown if f.uri_scheme().is_some_and(|s| s != "file") => {
                let op = gtk::MountOperation::new(window_of(e).as_ref());
                let t = f.clone();
                f.mount_enclosing_volume(gio::MountMountFlags::NONE, Some(&op), None::<&gio::Cancellable>, move |r| match r {
                    Ok(()) => go(&t),
                    Err(e) if e.matches(gio::IOErrorEnum::AlreadyMounted) => go(&t),
                    Err(e) => toast(&e.message().to_string()),
                });
            }
            gio::FileType::Unknown => {
                toast("That folder doesn't exist");
                return;
            }
            _ => {
                if let Some(parent) = f.parent() {
                    go(&parent);
                    select_later(&f);
                }
            }
        }
        if let Some(f) = files() {
            f.path_stack.set_visible_child_name("crumbs");
        }
    });
    let keys = gtk::EventControllerKey::new();
    keys.set_propagation_phase(gtk::PropagationPhase::Capture);
    keys.connect_key_pressed(|_, k, _, _| match k {
        gdk::Key::Escape => {
            if let (Some(f), Some(p)) = (files(), active()) {
                f.path_stack.set_visible_child_name("crumbs");
                p.focus();
            }
            glib::Propagation::Stop
        }
        gdk::Key::Tab => {
            complete();
            glib::Propagation::Stop
        }
        _ => glib::Propagation::Proceed,
    });
    entry.add_controller(keys);
    let focus = gtk::EventControllerFocus::new();
    focus.connect_leave(|_| {
        glib::idle_add_local_once(|| {
            if let Some(f) = files() {
                if !f.path_entry.has_focus() && !f.path_entry.is_focus() {
                    f.path_stack.set_visible_child_name("crumbs");
                }
            }
        });
    });
    entry.add_controller(focus);
    let stack = gtk::Stack::new();
    stack.set_hexpand(true);
    stack.set_transition_type(gtk::StackTransitionType::Crossfade);
    stack.set_transition_duration(kit::motion::paced(120) as u32);
    let path = gtk::Overlay::new();
    path.set_child(Some(&cs));
    let layer = fx::Canvas::new();
    path.add_overlay(&layer);
    path.set_measure_overlay(&layer, false);
    kit::tag::set(&crumbs, "digit-fx", layer);
    stack.add_named(&path, Some("crumbs"));
    stack.add_named(&entry, Some("entry"));
    let handle = gtk::WindowHandle::new();
    handle.set_child(Some(&stack));
    handle.set_hexpand(true);
    bar.append(&handle);
    let search = gtk::SearchEntry::new();
    search.add_css_class("search");
    search.set_placeholder_text(Some("Search"));
    // Narrow by default so a small window still fits; it widens as you type.
    search.set_width_chars(10);
    // Pane debounces enumeration; observe edits immediately to cancel old IO.
    search.connect_changed(|s| {
        if let Some(p) = active() {
            let q = s.text().to_string();
            p.search(&q, q.chars().count() >= 2);
        }
    });
    search.connect_stop_search(|s| {
        s.set_text("");
        if let Some(p) = active() {
            p.search("", false);
            p.focus();
        }
    });
    search.connect_activate(|_| {
        if let Some(p) = active() {
            p.focus();
            if p.sorted.n_items() > 0 {
                p.reveal(0);
            }
        }
    });
    bar.append(&search);
    // One button stepping through the views; it shows the one it goes to next.
    let view = kit::app::control("view_list", "");
    view.set_action_name(Some("win.view-toggle"));
    bar.append(&view);
    let split = kit::app::control("vertical_split", "");
    split.set_action_name(Some("win.split"));
    split.set_tooltip_text(Some("Split view (F3)"));
    bar.append(&split);
    let infob = kit::app::control("info", "");
    infob.set_action_name(Some("win.info"));
    infob.set_tooltip_text(Some("Info (Ctrl+I)"));
    bar.append(&infob);
    let more = kit::app::control("more_horiz", "");
    more.add_css_class("ctl-menu");
    more.connect_clicked(|b| popup::show_under(b, app_menu()));
    bar.append(&more);
    bar.append(&kit::app::controls(window, APP_ID));
    (bar.upcast(), crumbs, stack, entry, search, [back, forward, up, view, split, infob])
}

fn window_of(w: &impl IsA<gtk::Widget>) -> Option<gtk::Window> {
    w.root().and_downcast::<gtk::Window>()
}

fn css() -> String {
    let i = kit::style::ink();
    let (main, meta, accent, on_accent, risk) = (&i.main, &i.meta, &i.accent, &i.on_accent, &i.risk);
    let dyes = kit::folder::COLORS
        .iter()
        .map(|(key, _, shade)| (*key, *shade))
        .chain([("none", accent.as_str())])
        .map(|(key, shade)| format!(".pm-colors button.swatch.dye-{key} {{ background: {shade}; }}\n"))
        .collect::<String>();
    let own = format!(
        r#"
/* The bar along the top is quiet: only the search has a tile, and what's open is lit. */
.topbar {{ padding: 10px 8px 8px 12px; }}
.topbar button.ctl {{ min-width: 34px; min-height: 34px; }}
.topbar button.ctl.on, .topbar button.ctl.on:hover {{ background: {accent}; color: {on_accent}; }}
.topbar button.ctl.on .sym {{ font-variation-settings: "FILL" 1; }}
.topbar button.ctl:disabled {{ filter: none; color: alpha({main}, 0.30); }}
.topbar entry.search {{ background: @d_card; border-radius: var(--r-ctl); min-height: 22px; }}
button.crumb {{ background: transparent; border: none; box-shadow: none; color: {meta}; padding: 3px 8px; border-radius: max(3px, calc(var(--r-ctl) - 3px)); min-height: 22px; font-weight: 520; }}
button.crumb, button.pm-row, button.flat-row {{ transition: background 160ms ease, color 160ms ease, transform 260ms cubic-bezier(0.05, 0.7, 0.1, 1); }}
button.crumb:active {{ transform: scale(0.95); }}
button.flat-row:active {{ transform: scale(0.98); }}
button.crumb:hover {{ background: alpha({main}, 0.08); color: {main}; }}
button.crumb.here {{ color: {main}; }}
@keyframes crumb-in {{ from {{ opacity: 0; transform: translateX(12px); }} }}
.crumbs > .arriving {{ animation: crumb-in 220ms cubic-bezier(0.2, 0, 0, 1); }}
.crumb-sep {{ font-size: 16px; color: alpha({meta}, 0.6); }}
.crumbs {{ padding: 0 4px; }}
.side {{ background: @d_base; padding: 0 4px 6px 12px; }}
list.places {{ background: transparent; }}
list.places row {{ border-radius: var(--r-ctl); padding: 7px 14px; margin: 2px 0; font-weight: 520; color: {meta}; background: transparent; }}
list.places row:hover {{ background: alpha({main}, 0.06); }}
list.places row.head, list.places row.head:hover {{ background: transparent; padding: 14px 14px 5px 14px; margin: 0; }}
list.places row.head:first-child {{ padding-top: 4px; }}
.topbar .controls {{ margin: 0; }}
list.places row:selected {{ background: alpha({main}, 0.15); color: {main}; }}
list.places row:selected .place-icon {{ font-variation-settings: "FILL" 1; }}
.side-head {{ font-size: 14px; font-weight: 600; color: {main}; }}
.place-icon {{ font-size: 19px; }}
list.places row.device {{ padding: 6px 10px 6px 7px; }}
.ring {{ background: alpha({main}, 0.05); border-radius: 999px; color: {main}; }}
.ring .sym {{ font-size: 16px; font-variation-settings: "FILL" 1; }}
.ring .full, .drive-free.full {{ color: {risk}; }}
.drive-free {{ font-size: 11.5px; font-weight: 450; color: {meta}; }}
list.places row button.ctl {{ min-width: 24px; min-height: 24px; }}
.pane {{ background: mix(@d_base, @d_card, 0.35); border-radius: var(--r-card); margin: 0 8px 8px 0; }}
gridview.grid, columnview.list, columnview.list listview {{ background: transparent; color: {main}; }}
gridview.grid {{ padding: 12px; }}
gridview.grid > child {{ border-radius: 0; padding: 8px 4px; margin: 2px; background: transparent; outline: none; box-shadow: none; }}
gridview.grid > child:hover, gridview.grid > child:selected, gridview.grid > child:focus {{ background: transparent; }}
.thumbbox {{ border-radius: 14px; }}
gridview.grid > child:hover .thumbbox {{ background: alpha({main}, 0.05); }}
gridview.grid > child:selected .thumbbox, gridview.grid > child:active .thumbbox {{ background: alpha({main}, 0.13); }}
gridview.grid > child:active label.fname {{ background: alpha({accent}, 0.75); color: {on_accent}; }}
gridview.grid > child:focus-visible .thumbbox {{ box-shadow: inset 0 0 0 1.5px alpha({accent}, 0.7); }}
textview.inline-rename {{ padding: 1px 7px; border: none; outline: none; box-shadow: none; background: @d_field; color: {main}; border-radius: 7px; font-size: inherit; }}
textview.inline-rename > text {{ background: transparent; color: inherit; }}
textview.inline-rename.grid-name {{ font-size: 13px; }}
textview.inline-rename.error {{ color: {risk}; }}
label.fname {{ font-size: 13px; padding: 1px 7px; border-radius: 7px; }}
gridview.grid > child:selected label.fname {{ background: {accent}; color: {on_accent}; }}
columnview.list > header > button {{ background: transparent; border: none; box-shadow: none; color: {meta}; font-size: 12px; font-weight: 600; padding: 6px 10px; }}
columnview.list > listview > row {{ border-radius: 10px; margin: 1px 6px; }}
popover.pm > contents {{ padding: 6px; border-radius: var(--r-pop); background: @d_pop; box-shadow: 0 10px 30px rgba(0,0,0,0.35), 0 0 0 1px alpha({main}, 0.07); }}
button.pm-row {{ min-height: 30px; padding: 0 10px 0 8px; border-radius: max(4px, calc(var(--r-pop) - 6px)); border: none; box-shadow: none; background: transparent; color: {main}; }}
button.pm-row {{ outline: none; }}
button.pm-row:hover, button.pm-row:focus-visible {{ background: alpha({main}, 0.08); outline: none; box-shadow: none; }}
button.pm-row:active {{ background: alpha({accent}, 0.25); }}
button.pm-row:disabled {{ opacity: 0.4; }}
button.pm-row .pm-glyph {{ font-size: 17px; color: {meta}; min-width: 20px; }}
button.pm-row .pm-label {{ font-size: 13.5px; font-weight: 450; }}
button.pm-row .pm-accel {{ font-size: 12px; font-weight: 400; color: {meta}; margin-left: 20px; }}
button.pm-row .pm-trail {{ font-size: 17px; color: {meta}; margin-left: 8px; }}
button.pm-row.pm-danger .pm-label, button.pm-row.pm-danger .pm-glyph {{ color: {risk}; }}
button.pm-row.pm-back .pm-label {{ font-weight: 560; }}
.pm-colors {{ padding: 5px 9px; }}
.pm-colors button.swatch {{ min-width: 20px; min-height: 20px; }}
.pm-colors button.swatch:hover {{ transform: scale(1.12); }}
.pm-colors button.swatch:active {{ transform: scale(0.94); }}
.pm-colors button.swatch:checked {{ box-shadow: 0 0 0 2px {main}; }}
{dyes}
separator.pm-sep {{ margin: 4px 8px; background: alpha({main}, 0.08); min-height: 1px; }}
.place-remove {{ opacity: 0; min-width: 22px; min-height: 22px; padding: 0; }}
list.places row:hover .place-remove {{ opacity: 1; }}
columnview.list > listview > row:hover {{ background: alpha({main}, 0.05); }}
columnview.list > listview > row:active {{ background: alpha({main}, 0.10); }}
columnview.list > listview > row:selected {{ background: alpha({main}, 0.14); color: {main}; }}
columnview.list > listview > row > cell {{ padding: 5px 10px; }}
.cell:drop(active) .thumbbox {{ background: alpha({accent}, 0.20); box-shadow: inset 0 0 0 1.5px alpha({accent}, 0.70); }}
.cell:drop(active) label.fname {{ background: alpha({accent}, 0.80); color: {on_accent}; }}
.namecell:drop(active) {{ background: alpha({accent}, 0.18); border-radius: 8px; box-shadow: inset 0 0 0 1.5px alpha({accent}, 0.55); }}
list.places row:drop(active) {{ color: {main}; }}
button.crumb:drop(active) {{ background: alpha({accent}, 0.20); color: {main}; }}
.pane:drop(active), scrolledwindow:drop(active) {{ box-shadow: inset 0 0 0 1.5px alpha({accent}, 0.40); }}
rubberband {{ background: alpha({accent}, 0.18); border: 1px solid alpha({accent}, 0.6); border-radius: 6px; }}
columnview.list expander {{ color: {meta}; }}
.status-bar {{ padding: 2px 8px 4px 14px; min-height: 30px; }}
.status {{ color: {meta}; font-size: 12px; }}
button.zoom-step {{ min-width: 24px; min-height: 24px; padding: 0; border: none; border-radius: 99px; background: transparent; box-shadow: none; color: {meta}; transition: background-color 160ms ease, color 160ms ease; }}
button.zoom-step:hover {{ background: alpha({main}, 0.08); color: {main}; }}
button.zoom-step .sym {{ font-size: 16px; }}
.status-bar scale {{ margin: 0 4px; }}
.status-bar scale trough {{ min-height: 6px; border-radius: 3px; background: alpha({main}, 0.15); }}
.status-bar scale highlight {{ min-height: 6px; border-radius: 3px; }}
.status-bar scale slider {{ background: {accent}; min-width: 14px; min-height: 14px; margin: -4px; }}
.empty-icon {{ font-size: 64px; color: alpha({meta}, 0.5); }}
/* What's selected, in tiles as Settings' rows are. */
.info {{ margin: 0 8px 8px 0; }}
.info-tile {{ background: @d_card; border-radius: var(--r-pop); padding: 10px 16px; }}
.info-tile.head {{ padding: 16px; }}
.fact {{ padding: 5px 0; }}
.fact .value {{ font-size: 13px; font-weight: 520; }}
.info-art {{ margin: 6px 0; }}
.name.big {{ font-size: 17px; font-weight: 600; }}
.job {{ padding: 6px 4px; }}
.jobs {{ background: @d_card; border-radius: var(--r-pop); padding: 8px 8px 8px 16px; margin: 0 8px 8px 0; }}
.jobs progressbar trough, .jobs progressbar progress, .info progressbar trough, .info progressbar progress {{ min-height: 6px; border-radius: 3px; }}
.toast {{ background: @d_raised; color: {main}; border-radius: 999px; padding: 9px 18px; margin-bottom: 26px; box-shadow: 0 8px 24px rgba(0,0,0,0.5); }}
.trash-bar {{ background: @d_card; border-radius: var(--r-pop); padding: 10px 12px 10px 16px; margin: 0 8px 8px 0; }}
.look-backdrop {{ background: rgba(0,0,0,0.62); }}
window.look-layer {{ background: transparent; }}
.look {{ background: @d_card; border-radius: 22px; padding: 8px; box-shadow: 0 24px 60px rgba(0,0,0,0.6); }}
.look-head {{ margin: 4px 4px 0 10px; }}
.look-head button.ctl {{ background: alpha({main}, 0.08); color: {main}; }}
.look-head button.ctl:hover {{ background: alpha({main}, 0.15); }}
.look-head button.ctl:checked {{ background: {accent}; color: {on_accent}; }}
.stage {{ border-radius: 14px; }}
.stage > picture {{ border-radius: 14px; }}
scrolledwindow.look-scroll {{ background: mix(@d_base, @d_card, 0.5); border-radius: 16px; }}
textview.look-text, textview.look-text text {{ background: mix(@d_base, @d_card, 0.5); color: {main}; font-size: 13px; }}
textview.look-text.markdown, textview.look-text.markdown text {{ font-size: 15px; }}
tabstrip {{ margin-right: 8px; }}
tabstrip > tab {{ padding: 5px 6px 5px 14px; border-radius: var(--r-ctl); color: {meta}; font-weight: 520; min-height: 22px; transition: color 160ms ease, background-color 160ms ease; }}
tabstrip > tab:hover {{ background: alpha({main}, 0.06); }}
tabstrip > tab.here, tabstrip > tab.here:hover {{ background: transparent; color: {main}; }}
tabstrip > pill {{ background: alpha({main}, 0.15); border-radius: var(--r-ctl); }}
button.tab-close {{ min-width: 20px; min-height: 20px; }}
button.tab-close .sym {{ font-size: 14px; }}
paned > separator {{ background: none; background-image: none; border: none; box-shadow: none; outline: none; min-width: 8px; margin-left: -8px; }}
list.picker {{ background: transparent; }}
list.picker row {{ border-radius: 12px; }}
button.flat-row {{ background: transparent; border: none; box-shadow: none; padding: 0; border-radius: 14px; }}
button.flat-row:hover {{ background: alpha({main}, 0.06); }}
spinbutton {{ background: alpha({main}, 0.08); border-radius: 10px; border: none; box-shadow: none; color: {main}; }}
checkbutton check {{ border-radius: 6px; }}
checkbutton check:checked {{ background: {accent}; color: {on_accent}; }}
"#
    );
    format!("{}{}", kit::style::css(), rounded(&own, kit::style::look().round))
}

/// `css` with every corner scaled by `k`, the Roundness setting: Files' own rules are written at
/// the Rounded size. Pills (999px) stay pills.
fn rounded(css: &str, k: f64) -> String {
    const KEY: &str = "border-radius: ";
    let mut out = String::with_capacity(css.len());
    let mut rest = css;
    while let Some(at) = rest.find(KEY) {
        let (before, after) = rest.split_at(at + KEY.len());
        out.push_str(before);
        // Every corner the rule gives (`10px 10px 0 0` has four), up to its end.
        let end = after.find([';', '}']).unwrap_or(after.len());
        let value: Vec<String> = after[..end]
            .split(' ')
            .map(|v| match v.strip_suffix("px").and_then(|n| n.parse::<f64>().ok()) {
                Some(px) if px < 99.0 => format!("{:.1}px", px * k),
                _ => v.to_string(),
            })
            .collect();
        out.push_str(&value.join(" "));
        rest = &after[end..];
    }
    out.push_str(rest);
    out
}

fn build(app: &gtk::Application, start: &gio::File) -> Rc<Files> {
    let window = gtk::ApplicationWindow::builder().application(app).title("Files").default_width(1180).default_height(760).build();
    kit::scroll::smooth(&window);
    window.set_decorated(false);
    window.add_css_class("digit-settings");
    window.add_css_class("digit-files");
    actions(&window);
    let (head, crumbs, path_stack, path_entry, search, [back, forward, up, view_btn, split_btn, info_btn]) = header(&window);
    // In a narrow window the search field folds into this button.
    let search_btn = kit::app::control("search", "");
    search_btn.set_tooltip_text(Some("Search (Ctrl+F)"));
    search_btn.set_visible(false);
    search_btn.set_action_name(Some("win.search"));
    if let Some(bar) = search.parent().and_downcast::<gtk::Box>() {
        bar.insert_child_after(&search_btn, Some(&search));
    }
    let side = side::Side::new();
    let side_box = gtk::Box::new(gtk::Orientation::Vertical, 0);
    side_box.add_css_class("side");
    let side_width = kit::prefs::number(&kit::prefs::read(), SIDE_WIDTH, 208.0).clamp(SIDE_RANGE.0, SIDE_RANGE.1);
    side_box.set_size_request(side_width as i32, -1);
    side_box.append(&side.root);
    let side_wrap = gtk::Overlay::new();
    side_wrap.set_child(Some(&side_box));
    side_grip(&side_wrap, &side_box);
    let side_rev = gtk::Revealer::new();
    side_rev.set_transition_type(gtk::RevealerTransitionType::SlideRight);
    side_rev.set_transition_duration(kit::motion::paced(160) as u32);
    side_rev.set_child(Some(&side_wrap));
    side_rev.set_reveal_child(true);
    let first = new_column();
    let split = gtk::Paned::new(gtk::Orientation::Horizontal);
    split.set_wide_handle(false);
    split.set_start_child(Some(&first.root));
    split.set_resize_start_child(true);
    split.set_shrink_start_child(false);
    split.set_resize_end_child(true);
    split.set_shrink_end_child(false);
    let info = info::Info::new();
    let info_rev = gtk::Revealer::new();
    info_rev.set_transition_type(gtk::RevealerTransitionType::SlideLeft);
    info_rev.set_transition_duration(kit::motion::paced(160) as u32);
    info_rev.set_child(Some(&info.root));
    info_rev.set_reveal_child(kit::prefs::flag(&kit::prefs::read(), "files_info", false));
    // Their buttons light up while they're open, as Control Center's do.
    let light = |b: &gtk::Button, on: bool| if on { b.add_css_class("on") } else { b.remove_css_class("on") };
    light(&info_btn, info_rev.reveals_child());
    info_rev.connect_reveal_child_notify(move |r| light(&info_btn, r.reveals_child()));
    split.connect_end_child_notify(move |s| light(&split_btn, s.end_child().is_some()));
    let trash_bar_box = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    trash_bar_box.add_css_class("trash-bar");
    let trash_note = kit::ui::text("Items in the trash can be restored to where they were.", "sub");
    trash_note.set_ellipsize(gtk::pango::EllipsizeMode::End);
    trash_bar_box.append(&trash_note);
    let spacer = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    spacer.set_hexpand(true);
    trash_bar_box.append(&spacer);
    let rb = kit::ui::button("Restore", "");
    rb.set_action_name(Some("win.restore"));
    let eb = kit::ui::button("Empty Trash", "danger");
    eb.set_action_name(Some("win.empty-trash"));
    trash_bar_box.append(&rb);
    trash_bar_box.append(&eb);
    let trash_bar = gtk::Revealer::new();
    trash_bar.set_child(Some(&trash_bar_box));
    trash_bar.set_visible(false);
    let center = gtk::Box::new(gtk::Orientation::Vertical, 0);
    center.set_margin_start(8);
    center.append(&trash_bar);
    center.append(&split);
    let jobs = gtk::Box::new(gtk::Orientation::Vertical, 4);
    jobs.add_css_class("jobs");
    let jobs_rev = gtk::Revealer::new();
    jobs_rev.set_transition_type(gtk::RevealerTransitionType::SlideUp);
    jobs_rev.set_child(Some(&jobs));
    center.append(&jobs_rev);
    let body = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    body.append(&side_rev);
    body.append(&center);
    body.append(&info_rev);
    let main = gtk::Box::new(gtk::Orientation::Vertical, 0);
    main.append(&head);
    main.append(&body);
    let overlay = gtk::Overlay::new();
    overlay.set_child(Some(&main));
    let toast_label = kit::ui::text("", "toast");
    let toast_rev = gtk::Revealer::new();
    toast_rev.set_transition_type(gtk::RevealerTransitionType::Crossfade);
    toast_rev.set_child(Some(&toast_label));
    toast_rev.set_halign(gtk::Align::Center);
    toast_rev.set_valign(gtk::Align::End);
    toast_rev.set_can_target(false);
    overlay.add_overlay(&toast_rev);
    window.set_child(Some(&overlay));
    let keys = gtk::EventControllerKey::new();
    keys.set_propagation_phase(gtk::PropagationPhase::Capture);
    keys.connect_key_pressed(|_, k, _, m| {
        if k == gdk::Key::Escape && look::open() {
            look::close();
            return glib::Propagation::Stop;
        }
        if m.contains(gdk::ModifierType::CONTROL_MASK) && matches!(k, gdk::Key::Tab | gdk::Key::ISO_Left_Tab | gdk::Key::KP_Tab) {
            cycle_tab(if m.contains(gdk::ModifierType::SHIFT_MASK) || k == gdk::Key::ISO_Left_Tab { -1 } else { 1 });
            return glib::Propagation::Stop;
        }
        glib::Propagation::Proceed
    });
    window.add_controller(keys);
    action(&window, "shortcuts", shortcuts);
    let f = Rc::new(Files {
        window: window.clone(),
        split,
        columns: RefCell::new(vec![first]),
        current: Cell::new(0),
        crumbs,
        path_stack,
        path_entry,
        search,
        back,
        forward,
        up,
        view_btn,
        side,
        side_rev,
        side_auto: Cell::new(false),
        info_auto: Cell::new(false),
        search_btn,
        info,
        info_rev,
        jobs,
        jobs_rev,
        toast: toast_label,
        toast_rev,
        toast_gen: Cell::new(0),
        overlay,
        trash_bar,
        hold: RefCell::new(None),
    });
    WINDOWS.with(|s| s.borrow_mut().push(f.clone()));
    FILES.with(|s| *s.borrow_mut() = Some(f.clone()));
    window.connect_is_active_notify(|window| {
        if window.is_active() {
            kit::clock::follow_prefs(&kit::prefs::read());
            let focused = WINDOWS.with(|s| {
                let mut windows = s.borrow_mut();
                let i = windows.iter().position(|f| f.window == *window)?;
                let f = windows.remove(i);
                windows.push(f.clone());
                Some(f)
            });
            if let Some(f) = &focused { LAST_FOCUSED.with(|s| *s.borrow_mut() = Rc::downgrade(f)); }
            FILES.with(|s| *s.borrow_mut() = focused);
        }
    });
    // An empty search folds back into its button when you leave it in a narrow window.
    let leave = gtk::EventControllerFocus::new();
    let weak = Rc::downgrade(&f);
    leave.connect_leave(move |_| {
        if let Some(f) = weak.upgrade() {
            fit_later(&f);
        }
    });
    f.search.add_controller(leave);
    // Fit the content as the window is resized (or tiled narrow).
    let weak = Rc::downgrade(&f);
    window.connect_default_width_notify(move |_| {
        if let Some(f) = weak.upgrade() {
            fit_later(&f);
        }
    });
    new_tab(start);
    fit_later(&f);
    apply_sort(&kit::prefs::text(&kit::prefs::read(), "files_sort", "name"));
    window.connect_close_request(|_| {
        look::close();
        glib::Propagation::Proceed
    });
    window.connect_destroy(|window| {
        WINDOWS.with(|s| s.borrow_mut().retain(|f| f.window != *window));
        LAST_FOCUSED.with(|s| {
            if s.borrow().upgrade().is_some_and(|f| f.window == *window) {
                *s.borrow_mut() = WINDOWS.with(|w| w.borrow().last().map(Rc::downgrade).unwrap_or_default());
            }
        });
        FILES.with(|s| {
            if s.borrow().as_ref().is_some_and(|f| f.window == *window) {
                *s.borrow_mut() = WINDOWS.with(|w| w.borrow().last().cloned());
            }
        });
    });
    f
}

/// Opens `file` from a card shown over the screen for another program, with no window of its
/// own: without an app to open it, or when that app won't start, it shows selected in a new
/// window, which asks for an app or says what went wrong.
pub fn open_handed(file: &gio::File) {
    let Some(app) = gio::Application::default().and_downcast::<gtk::Application>() else { return };
    let ct = ops::content_type(file);
    let ctx = gdk::Display::default().map(|d| d.app_launch_context());
    match gio::AppInfo::default_for_type(&ct, !file.is_native()).map(|a| a.launch(std::slice::from_ref(file), ctx.as_ref())) {
        Some(Ok(())) => {}
        Some(Err(e)) => {
            open_paths(&app, vec![file.clone()], true);
            toast(&format!("Couldn't open: {}", e.message()));
        }
        None => {
            open_paths(&app, vec![file.clone()], true);
            ops::choose_app(&ct, vec![file.clone()]);
        }
    }
}

/// Opens `folder` in a new window.
pub fn open_folder(folder: &gio::File) {
    if let Some(app) = gio::Application::default().and_downcast::<gtk::Application>() {
        open_paths(&app, vec![folder.clone()], false);
    }
}

/// Opens `targets` in a new window, each after the first in a tab of it; with `select`, files
/// and folders alike show selected in the folder they're in.
fn open_paths(app: &gtk::Application, targets: Vec<gio::File>, select: bool) {
    let targets = if targets.is_empty() { vec![gio::File::for_path(glib::home_dir())] } else { targets };
    let mut first = true;
    for t in targets {
        let (dir, pick) = match t.query_file_type(gio::FileQueryInfoFlags::NONE, None::<&gio::Cancellable>) {
            gio::FileType::Directory | gio::FileType::Mountable if !select => (t.clone(), None),
            gio::FileType::Unknown if t.uri_scheme().is_some_and(|s| s != "file") => (t.clone(), None),
            _ => (t.parent().unwrap_or_else(|| t.clone()), Some(t.clone())),
        };
        if first || files().is_none() {
            build(app, &dir);
        } else {
            new_tab(&dir);
        }
        first = false;
        if let Some(p) = pick {
            select_later(&p);
        }
    }
    if let Some(f) = files() {
        f.window.present();
        f.hold.borrow_mut().take();
    }
}

#[derive(Debug, PartialEq)]
enum Request {
    Search { query: String, home: bool },
    Open { paths: Vec<OsString>, select: bool },
    /// Quick Look over the screen for files another program hands over, as the desktop does.
    Look { paths: Vec<OsString>, at: usize, from: Option<[f32; 4]>, output: Option<String> },
}

/// Paths stay as they're given, in any encoding: Quick Look's `--at` counts them all.
fn request(args: &[OsString]) -> Result<Request, &'static str> {
    let mut paths = Vec::new();
    let mut select = false;
    let (mut look, mut at, mut from, mut output) = (false, 0, None, None);
    let mut args = args.iter();
    let text = |args: &mut std::slice::Iter<OsString>, missing: &'static str| args.next().and_then(|a| a.to_str()).map(str::to_string).ok_or(missing);
    while let Some(arg) = args.next() {
        match arg.to_str() {
            Some("--look") => look = true,
            Some("--at") => at = text(&mut args, "--at needs a number")?.parse().map_err(|_| "--at needs a number")?,
            Some("--from") => {
                let rect: Vec<f32> = text(&mut args, "--from needs x,y,width,height")?.split(',').filter_map(|n| n.parse().ok()).collect();
                from = Some(<[f32; 4]>::try_from(rect).map_err(|_| "--from needs x,y,width,height")?);
            }
            Some("--output") => output = Some(text(&mut args, "--output needs a screen")?),
            Some(flag @ ("--search" | "--search-home")) => {
                let query = args.next().ok_or("Search needs a query")?.to_string_lossy().into_owned();
                if args.next().is_some() { return Err("Unexpected search argument"); }
                return Ok(Request::Search { query, home: flag == "--search-home" });
            }
            Some("--select") => select = true,
            Some("--") => { paths.extend(args.cloned()); break; }
            Some(flag) if flag.starts_with("--") => return Err("Unknown option"),
            _ => paths.push(arg.clone()),
        }
    }
    if look {
        return Ok(Request::Look { paths, at, from, output });
    }
    Ok(Request::Open { paths, select })
}

fn search_files(app: &gtk::Application, query: &str, home: bool) {
    let focused = if home { None } else { LAST_FOCUSED.with(|s| s.borrow().upgrade()) };
    let f = focused.unwrap_or_else(|| build(app, &gio::File::for_path(glib::home_dir())));
    // Select the target before updating the entry: its changed handler uses active().
    FILES.with(|s| *s.borrow_mut() = Some(f.clone()));
    f.search.set_text(query);
    if let Some(p) = active() { p.search(query, query.chars().count() >= 2); }
    f.window.present();
    f.search.grab_focus();
    f.hold.borrow_mut().take();
}

/// Answers "Show in folder" from other apps while it runs, in a Digit session where folders open
/// in Files. It takes that over from the shell, which answers it while Files is closed and gets
/// it back when Files quits; elsewhere the file manager there answers.
fn serve(app: &gtk::Application) {
    if !kit::setup::installed() || kit::app::folders_elsewhere().is_some() {
        return;
    }
    let app = app.clone();
    // Owned for as long as Files runs: the id has no drop that would let the name go.
    let _owner = gio::bus_own_name(
        gio::BusType::Session,
        kit::app::FILE_MANAGER,
        gio::BusNameOwnerFlags::REPLACE | gio::BusNameOwnerFlags::ALLOW_REPLACEMENT,
        move |conn, _| {
            let Ok(node) = gio::DBusNodeInfo::for_xml(kit::app::FILE_MANAGER_XML) else { return };
            let Some(iface) = node.lookup_interface(kit::app::FILE_MANAGER) else { return };
            let app = app.clone();
            let _ = conn
                .register_object("/org/freedesktop/FileManager1", &iface)
                .method_call(move |_, _, _, _, method, params, invocation| {
                    let uris: Vec<String> = params.child_value(0).get::<Vec<String>>().unwrap_or_default();
                    let files: Vec<gio::File> = uris.iter().filter(|u| !u.is_empty()).map(|u| gio::File::for_commandline_arg(u)).collect();
                    match method {
                        // A window of its own, where the user is: the one open may be on
                        // another workspace, and the app asking can't bring it forward.
                        "ShowFolders" => open_paths(&app, files, false),
                        "ShowItems" => open_paths(&app, files, true),
                        _ => {
                            open_paths(&app, files, true);
                            if let Some(f) = files_rc() {
                                if !f.info_rev.reveals_child() {
                                    toggle_info();
                                }
                            }
                        }
                    }
                    invocation.return_value(None);
                })
                .build();
        },
        |_, _| {},
        |_, _| {},
    );
}

fn files_rc() -> Option<Rc<Files>> {
    files()
}

/// GStreamer's GL sink shares GTK's EGL display and terminates it when a video closes.
/// On NVIDIA the window can never draw again, so this wins over libEGL's symbol (see build.rs).
#[unsafe(no_mangle)]
#[allow(non_snake_case)]
pub extern "C" fn eglTerminate(_display: *mut std::ffi::c_void) -> u32 {
    1
}

kit::layer_shell_first!();

/// The sidebar's width, which the user sets by dragging its edge.
const SIDE_WIDTH: &str = "files_side_width";
const SIDE_RANGE: (f64, f64) = (160.0, 360.0);

/// An unseen strip along the sidebar's right edge that drags its width. The drag is measured
/// on `wrap`, whose left edge stays put: measured on the moving edge itself, each step would
/// move what it's measured from, and the edge would shake.
fn side_grip(wrap: &gtk::Overlay, side: &gtk::Box) {
    const GRIP: f64 = 8.0;
    let grip = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    grip.set_size_request(GRIP as i32, -1);
    grip.set_halign(gtk::Align::End);
    grip.set_cursor_from_name(Some("col-resize"));
    wrap.add_overlay(&grip);
    let drag = gtk::GestureDrag::new();
    // The width when the drag began, while one is on: a press elsewhere in the sidebar is no drag.
    let start: Rc<Cell<Option<f64>>> = Rc::default();
    let (side_w, at) = (side.downgrade(), start.clone());
    drag.connect_drag_begin(move |g, x, _| {
        let Some(side) = side_w.upgrade() else { return };
        let w = side.width() as f64;
        if x < w - GRIP {
            at.set(None);
            g.set_state(gtk::EventSequenceState::Denied);
            return;
        }
        g.set_state(gtk::EventSequenceState::Claimed);
        at.set(Some(w));
    });
    let (side_w, at) = (side.downgrade(), start.clone());
    drag.connect_drag_update(move |_, dx, _| {
        if let (Some(side), Some(from)) = (side_w.upgrade(), at.get()) {
            side.set_size_request((from + dx).clamp(SIDE_RANGE.0, SIDE_RANGE.1).round() as i32, -1);
        }
    });
    let side_w = side.downgrade();
    drag.connect_drag_end(move |_, _, _| {
        if start.take().is_none() {
            return;
        }
        if let Some(side) = side_w.upgrade() {
            let _ = kit::prefs::set(SIDE_WIDTH, toml::Value::Integer(side.size_request().0 as i64));
        }
        if let Some(f) = files() {
            fit_later(&f);
        }
    });
    wrap.add_controller(drag);
}

fn main() -> glib::ExitCode {
    kit::app::lean("DIGIT_FILES_RENDERER");
    // GApplication forwards command lines to the primary. NON_UNIQUE would leave searches in a
    // fresh process without its windows.
    let app = gtk::Application::new(Some(APP_ID), gio::ApplicationFlags::HANDLES_COMMAND_LINE);
    app.connect_startup(|app| {
        gtk::Window::set_default_icon_name(APP_ID);
        if let Some(display) = gdk::Display::default() {
            kit::style::live_with(&display, css, art::refresh_accent);
        }
        // A folder given a color in Dolphin shows it here at once.
        kit::foldericon::follow(refresh_icons);
        accels(app);
        serve(app);
        tools::learn();
    });
    app.connect_command_line(|app, cmd| {
        let args: Vec<OsString> = cmd.arguments().into_iter().skip(1).collect();
        match request(&args) {
            Ok(Request::Search { query, home }) => search_files(app, &query, home),
            Ok(Request::Open { paths, select }) => {
                let targets = paths.iter().map(|a| cmd.create_file_for_arg(a)).collect();
                open_paths(app, targets, select);
            }
            Ok(Request::Look { paths, at, from, output }) => {
                let files = paths.iter().map(|a| cmd.create_file_for_arg(a)).collect();
                look::hand(app, cmd.clone(), files, at, from, output.as_deref());
            }
            Err(message) => {
                eprintln!("digit-files: {message}");
                return glib::ExitCode::FAILURE;
            }
        }
        glib::ExitCode::SUCCESS
    });
    let status = app.run();
    look::exit_status().map_or(status, glib::ExitCode::from)
}

#[cfg(test)]
mod rounded_tests {
    use super::rounded;

    #[test]
    fn corners_follow_roundness_and_pills_stay_pills() {
        let css = ".pane { border-radius: 16px; } .toast { border-radius: 999px; } .x { border-radius: 7px; margin: 2px; }";
        assert_eq!(rounded(css, 0.5), ".pane { border-radius: 8.0px; } .toast { border-radius: 999px; } .x { border-radius: 3.5px; margin: 2px; }");
        assert_eq!(rounded(css, 1.0), ".pane { border-radius: 16.0px; } .toast { border-radius: 999px; } .x { border-radius: 7.0px; margin: 2px; }");
        // Each corner of a rule that gives several.
        assert_eq!(rounded(".tab { border-radius: 10px 10px 0 0 }", 0.5), ".tab { border-radius: 5.0px 5.0px 0 0 }");
    }
}

#[cfg(test)]
mod command_tests {
    use super::{Request, request};
    use std::ffi::OsString;

    #[test]
    fn search_query_is_one_literal_argument() {
        for query in ["two words", "--select", "--service", "--search", "İstanbul 文書 🦀", "$(touch /tmp/nope); 'quoted'"] {
            let args: Vec<OsString> = vec!["--search".into(), query.into()];
            assert_eq!(request(&args), Ok(Request::Search { query: query.into(), home: false }));
        }
    }

    #[test]
    fn home_search_and_missing_query() {
        assert_eq!(request(&["--search-home".into(), "two words".into()]), Ok(Request::Search { query: "two words".into(), home: true }));
        assert!(request(&["--search".into()]).is_err());
        assert!(request(&["--search".into(), "one".into(), "two".into()]).is_err());
    }

    #[test]
    fn paths_and_select_parse() {
        assert_eq!(request(&["--select".into(), "/tmp/a b".into()]), Ok(Request::Open { paths: vec!["/tmp/a b".into()], select: true }));
        assert_eq!(request(&["--".into(), "--select".into()]), Ok(Request::Open { paths: vec!["--select".into()], select: false }));
    }

    #[test]
    fn quick_look_takes_its_files_start_icon_and_screen() {
        let args: Vec<OsString> = ["--look", "--at", "1", "--from", "10,20,64,64.5", "--output", "DP-1", "--", "/d/a", "/d/--b"].map(OsString::from).into();
        assert_eq!(request(&args), Ok(Request::Look { paths: vec!["/d/a".into(), "/d/--b".into()], at: 1, from: Some([10.0, 20.0, 64.0, 64.5]), output: Some("DP-1".into()) }));
        let args: Vec<OsString> = ["--look", "/d/a"].map(OsString::from).into();
        assert_eq!(request(&args), Ok(Request::Look { paths: vec!["/d/a".into()], at: 0, from: None, output: None }));
        assert!(request(&["--look".into(), "--from".into(), "1,2,3".into()]).is_err(), "a rect needs four numbers");
        assert!(request(&["--look".into(), "--at".into(), "x".into()]).is_err());
    }

    #[test]
    fn quick_look_keeps_names_in_any_encoding_so_the_start_stays_put() {
        use std::os::unix::ffi::OsStringExt;
        let latin = OsString::from_vec(b"/d/caf\xe9.txt".to_vec());
        let args: Vec<OsString> = vec!["--look".into(), "--at".into(), "1".into(), "--".into(), latin.clone(), "/d/notes.txt".into()];
        assert_eq!(request(&args), Ok(Request::Look { paths: vec![latin, "/d/notes.txt".into()], at: 1, from: None, output: None }));
    }
}
