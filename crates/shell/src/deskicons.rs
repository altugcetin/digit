//! Desktop files live on Bottom, above the Background wallpaper and below windows.
//! The wallpaper currently has no pointer controllers. This surface owns empty-desktop
//! clicks too, so rubber-band selection and external file drops work anywhere.
use crate::{
    app::App,
    draw::{self, Face},
    paint::{self, Paint},
    popmenu::{self, Row},
};
use gtk::{gdk, gio, glib, graphene, pango, prelude::*};
use gtk4_layer_shell::{Edge, KeyboardMode, Layer, LayerShell};
use kit::motion::{self, Tween};
use kit::palette::Rgb;
use serde::{Deserialize, Serialize};
use std::{
    cell::{Cell, RefCell},
    collections::{BTreeMap, BTreeSet, HashMap},
    path::{Path, PathBuf},
    rc::Rc,
    time::Duration,
};

mod drag;
mod grid;
mod import;
mod menu;
mod ops;
mod preview;
mod rename;
mod render;
mod state;
mod thumbs;
use self::{drag::*, grid::*, import::*, menu::*, ops::*, rename::*, render::*, state::*};
pub use self::menu::file_rows;

#[derive(Clone)]
struct FileData {
    name: String,
    path: PathBuf,
    label: String,
    icon: Option<String>,
    directory: bool,
    /// The color and glyph a folder is drawn with.
    folder: Option<kit::folder::Look>,
    /// Its type, for a picture or a video, which shows a thumbnail.
    media: Option<String>,
    stamp: thumbs::Stamp,
    launcher: bool,
    trusted: bool,
    /// The file itself, whatever it's called, as its device, inode and birth (seconds, then
    /// microseconds): a rename keeps them all, and a file made where another was just deleted,
    /// reusing its inode, is born later.
    id: FileId,
}
type FileId = (u32, u64, u64, u32);
// Preserve distinct Unix filenames even when their display names contain replacement
// characters. NUL cannot occur in a filename, so this prefix cannot collide with UTF-8.
fn name_key(name: &std::ffi::OsStr) -> String {
    name.to_str().map(str::to_owned).unwrap_or_else(|| {
        let mut key = String::from("\0");
        use std::fmt::Write;
        for byte in name.as_encoded_bytes() {
            let _ = write!(key, "{byte:02x}");
        }
        key
    })
}
fn scan(path: &Path) -> Result<Vec<FileData>, String> {
    std::fs::create_dir_all(path).map_err(|e| e.to_string())?;
    let mut out = Vec::new();
    visit_files(path, gio::Cancellable::NONE, |file| out.push(file))?;
    out.sort_by_cached_key(|f| (f.label.to_lowercase(), f.name.clone()));
    Ok(out)
}
fn visit_files(path: &Path, cancel: Option<&gio::Cancellable>, mut visit: impl FnMut(FileData)) -> Result<(), String> {
    let folder = gio::File::for_path(path);
    let files = folder.enumerate_children("standard::name,standard::display-name,standard::is-hidden,standard::type,standard::icon,standard::size,standard::fast-content-type,time::modified,time::modified-usec,unix::device,unix::inode,time::created,time::created-usec", gio::FileQueryInfoFlags::NONE, cancel).map_err(|e| e.to_string())?;
    while let Some(info) = files.next_file(cancel).map_err(|e| e.to_string())? {
        if info.is_hidden() || info.name().as_os_str().as_encoded_bytes().starts_with(b".") {
            continue;
        }
        let file = path.join(info.name());
        let launcher = file.extension().is_some_and(|e| e == "desktop");
        let trusted = launcher && std::fs::metadata(&file).is_ok_and(|m| std::os::unix::fs::PermissionsExt::mode(&m.permissions()) & 0o100 != 0);
        let app = trusted
            .then(|| gio_unix::DesktopAppInfo::from_filename(&file))
            .flatten();
        let directory = info.file_type() == gio::FileType::Directory;
        visit(FileData {
            media: if directory { None } else { thumbs::kind(&info) },
            stamp: (info.attribute_uint64("time::modified"), info.attribute_uint32("time::modified-usec"), info.size()),
            folder: directory.then(|| kit::folder::Look::of(&gio::File::for_path(&file), kit::foldericon::read(&file).as_deref())),
            name: name_key(info.name().as_os_str()),
            path: file,
            label: app
                .as_ref()
                .map(|a| a.display_name().to_string())
                .unwrap_or_else(|| info.display_name().to_string()),
            icon: app
                .as_ref()
                .and_then(kit::terminal::icon)
                .or_else(|| info.icon())
                .and_then(|i| i.to_string())
                .map(|i| i.to_string()),
            directory,
            id: (info.attribute_uint32("unix::device"), info.attribute_uint64("unix::inode"), info.attribute_uint64("time::created"), info.attribute_uint32("time::created-usec")),
            launcher,
            trusted,
        });
    }
    Ok(())
}
struct Item {
    data: FileData,
    icon: gdk::Paintable,
    label: pango::Layout,
    x: Tween,
    y: Tween,
    selected: Tween,
    /// Lit while files are held over it, a folder they'd go into.
    over: Tween,
    /// How far in it has come, 0 to 1: a file that turns up on the desktop grows in.
    appear: Tween,
}
impl Item {
    fn rect(&self, now: i64) -> Rect {
        Rect {
            x: self.x.value(now),
            y: self.y.value(now),
            w: CELL_W as f64,
            h: CELL_H as f64,
        }
    }
}
struct Rubber {
    start: (f64, f64),
    end: (f64, f64),
    initial: BTreeSet<String>,
    additive: bool,
}
struct Drag {
    start: (f64, f64),
    origins: BTreeMap<String, (f64, f64)>,
}
impl Drag {
    /// Always translate from the press, including motions before GTK starts DND.
    fn at(&self, x: f64, y: f64) -> BTreeMap<String, (f64, f64)> {
        let (dx, dy) = (x - self.start.0, y - self.start.1);
        self.origins
            .iter()
            .map(|(name, &(ox, oy))| (name.clone(), (ox + dx, oy + dy)))
            .collect()
    }
    fn restored(&self) -> BTreeMap<String, (f64, f64)> {
        self.at(self.start.0, self.start.1)
    }
    fn dropped(&self, grid: Grid, x: f64, y: f64, page: u32) -> Positions {
        let mut dx = x - self.start.0;
        let mut dy = y - self.start.1;
        let mut min_x = f64::INFINITY;
        let mut max_x = f64::NEG_INFINITY;
        let mut min_y = f64::INFINITY;
        let mut max_y = f64::NEG_INFINITY;
        for &(ox, oy) in self.origins.values() {
            min_x = min_x.min(ox);
            max_x = max_x.max(ox);
            min_y = min_y.min(oy);
            max_y = max_y.max(oy);
        }
        let right = (grid.width - CELL_W).max(0) as f64;
        let bottom = (grid.height - CELL_H).max(grid.top) as f64;
        // One translation preserves relative offsets even when dropped at an edge.
        // If a screen change made the group larger than the output, individual
        // clamping below takes priority over preserving those offsets.
        if max_x - min_x <= right {
            dx = dx.clamp(-min_x, right - max_x);
        }
        if max_y - min_y <= bottom - grid.top as f64 {
            dy = dy.clamp(grid.top as f64 - min_y, bottom - max_y);
        }
        self.origins
            .iter()
            .map(|(name, &(ox, oy))| {
                (
                    name.clone(),
                    grid.clamp(FreePos {
                        x: ox + dx,
                        y: oy + dy,
                        page,
                    }),
                )
            })
            .collect()
    }
}
// Prepared on press; only DragSource may turn this into a system drag. Keeping
// the original geometry here avoids re-hit-testing icons already following us.
struct DesktopDrag {
    movement: Drag,
    anchor: String,
    content: gdk::ContentProvider,
    preview: gdk::Paintable,
    visual: Option<gtk::Picture>,
    local_preview: bool,
    over_desktop: bool,
    target_output: Option<String>,
    hotspot: (i32, i32),
    pointer: (f64, f64),
    end: DragEnd,
    system: Option<gdk::Drag>,
    /// When GTK handed the drag to the compositor.
    started: i64,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
enum DragEnd {
    #[default]
    Active,
    Performed,
    Local,
    Ended,
}
#[derive(Clone, Copy)]
enum DragEvent {
    Performed,
    LocalDrop,
    Finished { moved: bool },
    Cancel,
    SourceEnd,
}
#[derive(Debug, PartialEq)]
enum DragResult {
    Restore,
    KeepLocal,
    AwaitRemoval,
}
fn drag_items_visible(system: bool, local_preview: bool, over_desktop: bool, end: DragEnd) -> bool {
    !system || end == DragEnd::Local || (local_preview && over_desktop)
}
impl DragEnd {
    fn event(&mut self, event: DragEvent) -> Option<DragResult> {
        if *self == Self::Ended {
            return None;
        }
        let result = match event {
            DragEvent::Performed => {
                if *self != Self::Local {
                    *self = Self::Performed;
                }
                return None;
            }
            DragEvent::LocalDrop => {
                *self = Self::Local;
                return None;
            }
            // GtkDragSource emits this inside GDK's terminal signal. It is not
            // evidence of success: handling drag-cancel also sets delete_data.
            DragEvent::SourceEnd => return None,
            _ if *self == Self::Local => DragResult::KeepLocal,
            DragEvent::Finished { moved: true } => DragResult::AwaitRemoval,
            _ => DragResult::Restore,
        };
        *self = Self::Ended;
        Some(result)
    }
}

/// Include the tile and text shadow, and keep fractional grabs despite GDK's
/// integer hotspot. Contents are translated by hot - pointer when composed.
fn preview_bounds(
    origins: &BTreeMap<String, (f64, f64)>,
    pointer: (f64, f64),
) -> (Rect, (i32, i32)) {
    let min_x = origins
        .values()
        .map(|p| p.0)
        .fold(pointer.0, f64::min)
        .floor()
        - 8.0;
    let min_y = origins
        .values()
        .map(|p| p.1)
        .fold(pointer.1, f64::min)
        .floor()
        - 8.0;
    let max_x = origins
        .values()
        .map(|p| p.0 + CELL_W as f64)
        .fold(pointer.0, f64::max)
        .ceil()
        + 8.0;
    let max_y = origins
        .values()
        .map(|p| p.1 + CELL_H as f64)
        .fold(pointer.1, f64::max)
        .ceil()
        + 8.0;
    (
        Rect {
            x: min_x,
            y: min_y,
            w: max_x - min_x,
            h: max_y - min_y,
        },
        (
            (pointer.0 - min_x).round() as i32,
            (pointer.1 - min_y).round() as i32,
        ),
    )
}
// Folder metadata, selection and persistence have one owner. GTK resources and
// transient geometry live on each surface (including scale-specific icons/layouts).
#[derive(Default)]
struct Folder {
    saved: Positions,
    outputs: BTreeMap<String, String>,
    selected: BTreeSet<String>,
    files: Vec<FileData>,
    primary: String,
    connected: Vec<String>,
    monitor: Option<gio::FileMonitor>,
    pending: Option<glib::SourceId>,
    loading: bool,
    dirty: bool,
    ready: bool,
    drag_names: BTreeSet<String>,
    moved_out: BTreeSet<String>,
    importing: bool,
}

fn item_output<'a>(saved: Option<&'a str>, connected: &[String], primary: &'a str) -> &'a str {
    saved
        .filter(|name| connected.iter().any(|c| c == name))
        .unwrap_or(primary)
}

// Missing outputs are temporary guests on primary. Never write their fallback
// coordinates over the connector's saved home, even after a geometry change.
fn place_output(
    names: &[String],
    saved: &Positions,
    outputs: &BTreeMap<String, String>,
    connected: &[String],
    primary: &str,
    output: &str,
    grid: Grid,
) -> Positions {
    let names: Vec<_> = names
        .iter()
        .filter(|n| item_output(outputs.get(*n).map(String::as_str), connected, primary) == output)
        .cloned()
        .collect();
    let home: Positions = saved
        .iter()
        .filter(|(n, _)| outputs.get(*n).is_none_or(|o| o == output))
        .map(|(n, p)| (n.clone(), *p))
        .collect();
    place(&names, &home, grid)
}

fn remember_output(
    positions: &Positions,
    saved: &mut Positions,
    outputs: &mut OutputNames,
    output: &str,
) {
    for (name, &pos) in positions {
        if outputs.get(name).is_none_or(|o| o == output) {
            saved.insert(name.clone(), pos);
            outputs.insert(name.clone(), output.to_owned());
        }
    }
}

// GTK may reset its click count when keyboard acquisition replaces the layer.
// Keep the user's click sequence in the surface model across that replacement.
struct ClickRecord {
    name: String,
    time: i64,
    point: (f64, f64),
}
impl ClickRecord {
    fn follows(
        &self,
        name: &str,
        time: i64,
        point: (f64, f64),
        interval: i64,
        distance: f64,
    ) -> bool {
        self.name == name
            && (0..=interval).contains(&(time - self.time))
            && (self.point.0 - point.0).abs() <= distance
            && (self.point.1 - point.1).abs() <= distance
    }
}

#[derive(Clone)]
struct IncomingDrag {
    preview: gdk::Paintable,
    pointer: (f64, f64),
    hotspot: (i32, i32),
}

struct Desktop {
    /// The [`ICON_LOOK`] its items' icons were made under.
    icon_look: u64,
    // The item being renamed: its label is the editor while that lasts.
    renaming: Option<String>,
    shared: Rc<RefCell<Folder>>,
    output: String,
    primary: bool,
    keyboard: bool,
    sequence: crate::wallpaper::Sequence,
    acquiring: bool,
    pointer_down: bool,
    /// Where the pointer is while it's over this desktop.
    hover: Option<(f64, f64)>,
    preview: preview::State,
    last_click: Option<ClickRecord>,
    retiring: Option<gtk::Window>,
    theme: Option<(gtk::IconTheme, glib::SignalHandlerId)>,
    // Surface render caches; saved is a working copy for imports/rename/drag.
    baseline: Positions,
    incoming: Option<IncomingDrag>,
    app: std::rc::Weak<App>,
    window: gtk::Window,
    paint: Paint,
    monitor: gdk::Monitor,
    folder: PathBuf,
    grid: Grid,
    geometry: (i32, i32, i32),
    items: Vec<Item>,
    positions: Positions,
    saved: Positions,
    selected: BTreeSet<String>,
    page: u32,
    rubber: Option<Rubber>,
    drag: Option<DesktopDrag>,
    importing: bool,
    pending_imports: Positions,
    ticking: bool,
    closed: bool,
    rename_window: Option<gtk::Window>,
    rename_pending: Option<String>,
    /// Whether the folder has been read once: what turns up after that grows in.
    scanned: bool,
}
thread_local! {
    static DESKTOPS: RefCell<Vec<Rc<RefCell<Desktop>>>> = const { RefCell::new(Vec::new()) };
    static FOLDER: RefCell<Option<Rc<RefCell<Folder>>>> = const { RefCell::new(None) };
    // One serial writer across surface replacements; the newest queued state wins.
    static FOCUS_GENERATION: Cell<u64> = const { Cell::new(0) };
    static WRITING: Cell<bool> = const { Cell::new(false) };
    /// The window focus last went to, which Hyprland gives it back to as a layer closes.
    static LAST_WINDOW: Cell<Option<u64>> = const { Cell::new(None) };
    /// Until when focus going back to that window is the compositor's doing, see
    /// `reclaim_keyboard`, and which window that is.
    static QUIET: Cell<Option<(i64, Option<u64>)>> = const { Cell::new(None) };
    static TO_WRITE: RefCell<Option<(Positions, BTreeMap<String, String>)>> = const { RefCell::new(None) };
}

/// Renaming happens in the icon's label: plain text with a thin plate, no field around it.
pub fn style(display: &gdk::Display) {
    let windows = gtk::Window::toplevels();
    windows.connect_items_changed(|windows, at, _, added| {
        for n in at..at + added {
            if let Some(window) = windows.item(n).and_downcast::<gtk::Window>() {
                window.connect_is_active_notify(|window| {
                    if !window.has_css_class("digit-lock")
                        && window.is_active()
                        && window.is_layer_window()
                        && paint::layer_namespace(window).as_deref() != Some("digit-desktop-icons")
                    {
                        defer_release_keyboard();
                    }
                });
                window.connect_map(|window| {
                    if !window.has_css_class("digit-lock")
                        && window.is_layer_window()
                        && paint::layer_namespace(window).as_deref() != Some("digit-desktop-icons")
                        && (matches!(window.layer(), Layer::Top | Layer::Overlay)
                            || window.keyboard_mode() != KeyboardMode::None)
                    {
                        defer_release_keyboard();
                    }
                });
            }
        }
    });
    let css = gtk::CssProvider::new();
    css.load_from_string(
        "entry.desk-rename { background: rgba(0,0,0,0.58); color: white; caret-color: white; border: none; outline: none; box-shadow: none; \
         border-radius: 6px; min-height: 0; padding: 1px 6px; margin: 0; font-size: 13px; font-weight: 520; } \
         entry.desk-rename text selection { background: rgba(255,255,255,0.32); color: white; } \
         entry.desk-rename.error { box-shadow: inset 0 0 0 1px rgb(255,69,58); } \
         label.desk-rename-error { color: white; font-size: 12px; text-shadow: 0 1px 3px rgba(0,0,0,0.6); }",
    );
    gtk::style_context_add_provider_for_display(
        display,
        &css,
        crate::style::SHEET,
    );
}

#[derive(Clone, Copy)]
enum KeyboardEvent {
    Select,
    Clear,
    /// The user clicked the desktop itself (or dragged a band on it): it becomes the
    /// active place, like a file manager window, so Ctrl+A and paste work with nothing
    /// selected yet.
    Clicked,
    Window,
    Overlay,
}
fn keyboard_requested(selected: bool, event: KeyboardEvent) -> bool {
    (selected && matches!(event, KeyboardEvent::Select)) || matches!(event, KeyboardEvent::Clicked)
}

fn release_surface_for(d: &Rc<RefCell<Desktop>>, event: KeyboardEvent) -> bool {
    let (window, retiring) = {
        let mut d = d.borrow_mut();
        if !d.keyboard {
            return false;
        }
        d.sequence = Default::default();
        d.keyboard = keyboard_requested(!d.selected.is_empty() || can_undo(), event);
        d.acquiring = false;
        (d.window.clone(), d.retiring.take())
    };
    window.set_keyboard_mode(KeyboardMode::None);
    if let Some(retiring) = retiring {
        retiring.destroy();
    }
    true
}

fn release_surface(d: &Rc<RefCell<Desktop>>) -> bool {
    release_surface_for(d, KeyboardEvent::Overlay)
}

/// Hyprland 0.57 Window.cpp's LS-focus check marks new windows NO_INITIAL_FOCUS.
/// LayerSurface::onCommit(None) only refocuses the *old* last window. Correct that
/// once for the exact openwindow address, after GTK committed the mode change.
fn needs_focus_correction(opened: u64, previous: Option<u64>, current: Option<u64>) -> bool {
    current != Some(opened) && (current.is_none() || current == previous)
}

pub fn window_focus(opened: Option<u64>, focused: Option<u64>) {
    if focused.is_some() {
        LAST_WINDOW.set(focused);
    }
    if opened.is_none() && QUIET.take().is_some_and(|quiet| refocus_after_overlay(quiet, glib::monotonic_time(), focused)) {
        return;
    }
    let current = surfaces();
    if !current.iter().any(|d| d.borrow().keyboard) {
        return;
    }
    let previous = opened.and_then(|_| crate::compositor::focused_id());
    let mut released = false;
    for d in current {
        released |= release_surface_for(&d, KeyboardEvent::Window);
    }
    if let (true, Some(id)) = (released, opened) {
        // GTK's configure/paint commit runs before an idle at DEFAULT_IDLE.
        // A display roundtrip then orders the layer commit before IPC focus.
        let generation = FOCUS_GENERATION.get();
        glib::idle_add_local_once(move || {
            if FOCUS_GENERATION.get() != generation {
                return;
            }
            if let Some(display) = gdk::Display::default() {
                display.sync();
            }
            // Preserve any newer user/application focus that won the race.
            let focused = crate::compositor::focused_id();
            if needs_focus_correction(id, previous, focused) {
                crate::compositor::focus(id);
            }
        });
    }
}

/// Called before shell overlays take over and for compositor open/focus events.
/// Selection remains visible, but only another desktop gesture can reacquire keys.
pub fn release_keyboard() -> bool {
    FOCUS_GENERATION.set(FOCUS_GENERATION.get().wrapping_add(1));
    let mut released = false;
    for d in surfaces() {
        released |= release_surface(&d);
    }
    released
}

fn defer_release_keyboard() {
    FOCUS_GENERATION.set(FOCUS_GENERATION.get().wrapping_add(1));
    let generation = FOCUS_GENERATION.get();
    glib::idle_add_local_once(move || {
        if FOCUS_GENERATION.get() == generation {
            release_keyboard();
        }
    });
}

/// Takes the keyboard back once one of the desktop's own overlays, its menu or the rename
/// field, has closed: they took it, and the selection under them still wants it.
/// As such an overlay goes, Hyprland gives focus back to the last window. That isn't the
/// user's choice, so that one focus change is ignored, if it comes within a moment; focus going
/// anywhere else is the user's or an app's, and still counts.
fn reclaim_keyboard(d: &Rc<RefCell<Desktop>>) {
    let back = LAST_WINDOW.get().or_else(crate::compositor::focused_id);
    QUIET.set(quiet_after_overlay(back, crate::compositor::niri_running(), glib::monotonic_time()));
    focus_desktop(d, true);
    acquire_after_release(d);
}

/// How long, and for which window, a focus change after an overlay closed is the compositor's
/// (see `reclaim_keyboard`). Not knowing yet which window had focus (just after the shell
/// started), Hyprland's is any one change in that moment. niri gives focus back to the desktop's
/// layer instead, which sends no window, so there, unknown, nothing is the compositor's.
fn quiet_after_overlay(back: Option<u64>, niri: bool, now: i64) -> Option<(i64, Option<u64>)> {
    (back.is_some() || !niri).then_some((now + 400_000, back))
}

/// Whether focus going to `focused` at `now` is the compositor's refocus that `quiet` waits for.
fn refocus_after_overlay((until, back): (i64, Option<u64>), now: i64, focused: Option<u64>) -> bool {
    now < until && (back.is_none() || focused == back)
}

fn focus_selection(d: &Rc<RefCell<Desktop>>) {
    focus_desktop(d, false);
}

/// Takes the keyboard for the selection, or for any click on the desktop (`clicked`).
fn focus_desktop(d: &Rc<RefCell<Desktop>>, clicked: bool) {
    FOCUS_GENERATION.set(FOCUS_GENERATION.get().wrapping_add(1));
    let target = {
        let mut d = d.borrow_mut();
        let wanted = !d.selected.is_empty() || can_undo();
        let event = if wanted {
            KeyboardEvent::Select
        } else if clicked {
            KeyboardEvent::Clicked
        } else {
            KeyboardEvent::Clear
        };
        let requested = keyboard_requested(wanted, event);
        d.acquiring |= requested && !d.keyboard;
        d.keyboard = requested;
        d.keyboard.then(|| (d.window.clone(), d.paint.clone()))
    };
    if let Some((window, paint)) = target {
        window.set_keyboard_mode(KeyboardMode::OnDemand);
        paint.grab_focus();
        if window.is_active() {
            release_other_keyboards(d);
        }
    }
}
fn release_other_keyboards(d: &Rc<RefCell<Desktop>>) {
    for other in surfaces() {
        if !Rc::ptr_eq(&other, d) {
            release_surface(&other);
        }
    }
}

// None -> OnDemand on an already mapped layer does not grant keyboard focus
// in Hyprland 0.57 (LayerSurface::onCommit), nor niri's layer-shell handler.
// Remap *after* the pointer sequence ends if it did not receive focus. Mapping
// OnDemand requests focus on both compositors, without an Exclusive grab or
// breaking the click/DND implicit pointer grab. External focus cancels acquiring.
fn acquire_after_release(d: &Rc<RefCell<Desktop>>) {
    let weak = Rc::downgrade(d);
    glib::idle_add_local_once(move || {
        let Some(d) = weak.upgrade() else { return };
        let target = {
            let state = d.borrow();
            (!state.closed
                && state.keyboard
                && state.acquiring
                && !state.pointer_down
                && state.drag.is_none()
                && state.rubber.is_none()
                && state.retiring.is_none())
            .then(|| {
                (
                    state.window.clone(),
                    state.paint.clone(),
                    state.monitor.clone(),
                )
            })
        };
        if let Some((old, paint, monitor)) = target {
            // list_toplevels, not toplevels(): that model's item type isn't Window, and a typed
            // iter over it panics.
            let overlay = gtk::Window::list_toplevels()
                .into_iter()
                .filter_map(|w| w.downcast::<gtk::Window>().ok())
                .any(|w| {
                    !w.has_css_class("digit-lock")
                        && w.is_visible()
                        && w.is_layer_window()
                        && paint::layer_namespace(&w).as_deref() != Some("digit-desktop-icons")
                        && w.keyboard_mode() != KeyboardMode::None
                });
            if overlay {
                release_keyboard();
                return;
            }
            // Keep the old buffer mapped until the new OnDemand surface receives
            // keyboard focus. Unmapping first would refocus the old app and send
            // a misleading activewindow event during acquisition.
            let window = desktop_window(&monitor, KeyboardMode::OnDemand);
            // The old surface shows a still copy of the icons until the new one has drawn:
            // emptying it at once made every icon blink. It empties right after that first
            // frame, since two surfaces on top of each other double the labels' shadows.
            let still = gtk::Picture::for_paintable(&gtk::WidgetPaintable::new(Some(&paint)).current_image());
            still.set_can_shrink(true);
            still.set_content_fit(gtk::ContentFit::Fill);
            old.set_child(Some(&still));
            window.set_child(Some(&paint));
            {
                let mut state = d.borrow_mut();
                state.retiring = Some(old.clone());
                state.window = window.clone();
            }
            watch_focus(&d, &window);
            window.present();
            paint.grab_focus();
            // Tick callbacks run before a frame is drawn: the second tick comes after the
            // first frame went out.
            let (old, frames) = (old.downgrade(), std::cell::Cell::new(0));
            paint.add_tick_callback(move |_, _| {
                frames.set(frames.get() + 1);
                if frames.get() < 2 {
                    return glib::ControlFlow::Continue;
                }
                if let Some(old) = old.upgrade() {
                    old.set_child(gtk::Widget::NONE);
                }
                glib::ControlFlow::Break
            });
        }
    });
}

fn selected_files(d: &Rc<RefCell<Desktop>>) -> Vec<FileData> {
    let shared = { d.borrow().shared.clone() };
    let f = shared.borrow();
    f.files
        .iter()
        .filter(|i| f.selected.contains(&i.name))
        .cloned()
        .collect()
}

fn surfaces() -> Vec<Rc<RefCell<Desktop>>> {
    DESKTOPS.with(|s| s.borrow().clone())
}

fn destroy_surface(d: &Rc<RefCell<Desktop>>) {
    let (window, retiring, theme) = {
        let mut state = d.borrow_mut();
        state.closed = true;
        (
            state.window.clone(),
            state.retiring.take(),
            state.theme.take(),
        )
    };
    preview::close(d);
    cancel_drag(d);
    close_rename(d, None);
    if let Some((theme, handler)) = theme {
        theme.disconnect(handler);
    }
    if let Some(retiring) = retiring {
        retiring.destroy();
    }
    window.destroy();
}

pub fn apply(app: &Rc<App>) {
    let enabled = app.prefs.borrow().desktop_icons;
    let monitors = kit::screens::all();
    let names: Vec<_> = monitors.iter().map(kit::screens::name).collect();
    let primary = app.primary_name();
    let current = surfaces();
    if current.iter().any(|d| d.try_borrow_mut().is_err()) {
        let app = app.clone();
        glib::idle_add_local_once(move || apply(&app));
        return;
    }
    if !enabled {
        DESKTOPS.with(|s| s.borrow_mut().clear());
        let shared = FOLDER.with(|s| s.borrow_mut().take());
        if let Some(shared) = shared {
            let (monitor, pending) = {
                let mut shared = shared.borrow_mut();
                (shared.monitor.take(), shared.pending.take())
            };
            if let Some(m) = monitor {
                m.cancel();
            }
            if let Some(p) = pending {
                p.remove();
            }
        }
        for d in current {
            destroy_surface(&d);
        }
        return;
    }
    let shared = FOLDER.with(|f| f.borrow().clone()).unwrap_or_else(|| {
        let shared = Rc::new(RefCell::new(Folder::default()));
        FOLDER.with(|f| *f.borrow_mut() = Some(shared.clone()));
        shared
    });
    {
        let mut f = shared.borrow_mut();
        f.primary = primary.clone();
        f.connected = names;
    }
    let mut keep = Vec::new();
    for d in current {
        if !app.prefs.borrow().desktop_folder_preview {
            preview::close(&d);
        }
        let (old_monitor, output, geometry, paint) = {
            let d = d.borrow();
            (
                d.monitor.clone(),
                d.output.clone(),
                d.geometry,
                d.paint.clone(),
            )
        };
        let fits = monitors
            .iter()
            .find(|m| **m == old_monitor)
            .is_some_and(|m| {
                let g = m.geometry();
                geometry == (g.width(), g.height(), app.reserve())
                    && paint.scale_factor() == m.scale_factor()
            });
        if fits {
            d.borrow_mut().primary = output == primary;
            keep.push(d);
        } else {
            destroy_surface(&d);
        }
    }
    DESKTOPS.with(|s| *s.borrow_mut() = keep);
    let mut made = false;
    for monitor in monitors {
        let output = monitor
            .connector()
            .map(|c| c.to_string())
            .unwrap_or_default();
        if !surfaces().iter().any(|d| d.borrow().output == output) {
            create_surface(app, monitor, shared.clone(), output == primary);
            made = true;
        }
    }
    // Every settings change lands here. Only a new surface needs the folder read again;
    // otherwise the icons just make room for widgets that moved, without rebuilding them.
    if made || !shared.borrow().ready {
        if let Some(d) = surfaces().first() {
            refresh(d);
        }
        return;
    }
    for d in surfaces() {
        let busy = {
            let state = d.borrow();
            state.drag.is_some() || state.rubber.is_some() || state.importing
        };
        if !busy {
            d.borrow_mut().layout(true);
            animate(&d);
        }
    }
}

/// A right click on a widget's own surface at (`x`, `y`) in it: the desktop's menu there, as
/// anywhere else on the widget.
pub fn widget_menu(app: &App, output: &str, name: &'static str, (x, y): (f64, f64)) {
    let Some(d) = surfaces().into_iter().find(|d| d.borrow().output == output) else { return };
    let screen = (d.borrow().geometry.0, d.borrow().geometry.1);
    let Some((ox, oy)) = crate::deskcards::origin_of(app, name, output, screen) else { return };
    menu(&d, false, ox + x, oy + y, Some(name));
}

/// The desktop widget at (`x`, `y`) on `d`'s screen, by the name its settings go under.
fn widget_at(d: &Rc<RefCell<Desktop>>, x: f64, y: f64) -> Option<&'static str> {
    let d = d.borrow();
    let app = d.app.upgrade().filter(|app| app.cfg.wallpaper)?;
    let screen = (d.geometry.0, d.geometry.1);
    let places = crate::batterywidget::places(&app, &d.output);
    let devices = crate::batteries::list(&app).len().min(crate::batterywidget::SHOWN);
    let battery = crate::batterywidget::card_rect(&places[1], devices, screen, app.reserve(), crate::desk::room(&app, &d.output), crate::dock::room(&d.output), app.prefs.borrow().size_of("battery"), crate::batterywidget::opened(&d.output));
    let clock = crate::desk::rect(&app, &d.output, screen);
    let all = clock.map(|r| ("clock", r)).into_iter().chain(battery.map(|r| ("battery", r))).chain(crate::deskcards::named_rects(&app, &d.output, screen));
    // The others can't be seen while the words have the screen to themselves.
    let away = crate::alone::away(&d.output);
    all.into_iter().filter(|(name, _)| !away || *name == "lyrics").find(|(_, r)| x >= r.x && x <= r.x + r.w && y >= r.y && y <= r.y + r.h).map(|(name, _)| name)
}

/// The Now playing buttons moved, came or went: each surface leaves their place again, with its
/// next frame.
pub fn widget_buttons_moved() {
    for d in surfaces() {
        if let Ok(d) = d.try_borrow() {
            d.paint.queue_draw();
        }
    }
}

/// Takes every click on the screen but the Now playing buttons and the System widget's rings and
/// buttons. The widgets share this surface's
/// layer, and the one mapped last is on top: this surface is mapped again whenever it asks for
/// the keyboard, and would then cover the buttons. Called on each draw, so a new surface takes
/// it with its first frame.
fn leave_widget_buttons(d: &Rc<RefCell<Desktop>>) {
    let Ok(d) = d.try_borrow() else { return };
    let (Some(app), Some(surface)) = (d.app.upgrade(), d.window.surface()) else { return };
    if crate::alone::away(&d.output) {
        surface.set_input_region(Some(&gtk::cairo::Region::create()));
        return;
    }
    let (w, h) = (d.geometry.0, d.geometry.1);
    let region = gtk::cairo::Region::create_rectangle(&gtk::cairo::RectangleInt::new(0, 0, w, h));
    for r in crate::deskcards::media_buttons(&app, &d.output, (w, h)).into_iter().chain(crate::deskcards::system_buttons(&app, &d.output, (w, h))).chain(crate::batterywidget::buttons(&app, &d.output, (w, h))) {
        let _ = region.subtract_rectangle(&gtk::cairo::RectangleInt::new(r.x.floor() as i32, r.y.floor() as i32, r.w.ceil() as i32 + 1, r.h.ceil() as i32 + 1));
    }
    surface.set_input_region(Some(&region));
}

/// The icons on the screen `output` leave it to the lyrics: whatever was going on with them ends,
/// and nothing reaches them until they're back.
pub fn hidden(output: &str) {
    for d in surfaces().into_iter().filter(|d| d.borrow().output == output) {
        preview::close(&d);
        cancel_pending_drag(&d);
        end_band(&d, true);
        close_rename(&d, None);
        release_surface(&d);
        {
            let mut state = d.borrow_mut();
            state.hover = None;
            let left = state.selected.iter().filter(|n| !state.positions.contains_key(*n)).cloned().collect();
            state.select(left);
        }
        animate(&d);
    }
}

fn desktop_window(monitor: &gdk::Monitor, mode: KeyboardMode) -> gtk::Window {
    let window = gtk::Window::new();
    window.init_layer_shell();
    window.set_layer(Layer::Bottom);
    window.set_namespace(Some("digit-desktop-icons"));
    window.set_monitor(Some(monitor));
    // Selection can request the keyboard; external focus always revokes that request.
    window.set_keyboard_mode(mode);
    window.set_exclusive_zone(-1);
    for edge in [Edge::Top, Edge::Bottom, Edge::Left, Edge::Right] {
        window.set_anchor(edge, true);
    }
    window.add_css_class("digit");
    window
}

fn watch_focus(d: &Rc<RefCell<Desktop>>, window: &gtk::Window) {
    let weak = Rc::downgrade(d);
    window.connect_is_active_notify(move |window| {
        let weak = weak.clone();
        let window = window.downgrade();
        // Other panels can change focus while updating their own RefCell model.
        // Leave the synchronous GTK signal stack before changing any GTK state.
        glib::idle_add_local_once(move || {
            let (Some(d), Some(window)) = (weak.upgrade(), window.upgrade()) else {
                return;
            };
            let active = window.is_active();
            let (release, retiring) = {
                let mut state = d.borrow_mut();
                if state.window != window {
                    return;
                }
                let retiring = if active {
                    state.acquiring = false;
                    state.retiring.take()
                } else {
                    None
                };
                (!active && !state.acquiring, retiring)
            };
            if active {
                release_other_keyboards(&d);
            }
            if let Some(retiring) = retiring {
                retiring.destroy();
            }
            if release {
                release_surface(&d);
            }
        });
    });
}

fn create_surface(
    app: &Rc<App>,
    monitor: gdk::Monitor,
    shared: Rc<RefCell<Folder>>,
    primary: bool,
) {
    let g = monitor.geometry();
    let window = desktop_window(&monitor, KeyboardMode::None);
    let paint = Paint::new(1, 1);
    paint.set_hexpand(true);
    paint.set_vexpand(true);
    paint.set_focusable(true);
    window.set_child(Some(&paint));
    let folder = desktop_folder();
    let output = monitor
        .connector()
        .map(|c| c.to_string())
        .unwrap_or_default();
    let desktop = Rc::new(RefCell::new(Desktop {
        shared,
        output,
        primary,
        keyboard: false,
        sequence: Default::default(),
        acquiring: false,
        pointer_down: false,
        hover: None,
        preview: preview::State::default(),
        last_click: None,
        retiring: None,
        scanned: false,
        theme: None,
        baseline: Positions::new(),
        incoming: None,
        app: Rc::downgrade(app),
        window: window.clone(),
        paint: paint.clone(),
        monitor,
        folder,
        grid: Grid::new(g.width(), g.height(), app.reserve() + 24),
        geometry: (g.width(), g.height(), app.reserve()),
        items: Vec::new(),
        positions: Positions::new(),
        saved: Positions::new(),
        selected: BTreeSet::new(),
        page: 0,
        rubber: None,
        drag: None,
        importing: false,
        icon_look: ICON_LOOK.get(),
        pending_imports: Positions::new(),
        ticking: false,
        closed: false,
        rename_window: None,
        renaming: None,
        rename_pending: None,
    }));
    let weak = Rc::downgrade(&desktop);
    paint.on_draw(move |s| {
        if let Some(d) = weak.upgrade() {
            leave_widget_buttons(&d);
            draw_desktop(&d, s);
        }
    });
    controllers(&desktop, &paint);
    crate::alone::join(&paint, &desktop.borrow().output);
    let theme = gtk::IconTheme::for_display(&paint.display());
    let weak = Rc::downgrade(&desktop);
    let handler = theme.connect_changed(move |_| {
        ICON_LOOK.set(ICON_LOOK.get() + 1);
        if let Some(d) = weak.upgrade() {
            refresh(&d);
        }
    });
    desktop.borrow_mut().theme = Some((theme, handler));
    DESKTOPS.with(|d| d.borrow_mut().push(desktop.clone()));
    watch_focus(&desktop, &window);
    window.present();
}

impl Desktop {
    fn visible(&self, item: &Item) -> bool {
        if self.shared.borrow().moved_out.contains(&item.data.name) {
            return false;
        }
        if let Some(drag) = &self.drag
            && drag.movement.origins.contains_key(&item.data.name)
        {
            return drag_items_visible(
                drag.system.is_some(),
                drag.local_preview,
                drag.over_desktop,
                drag.end,
            ) && (drag.end != DragEnd::Local
                || self
                    .positions
                    .get(&item.data.name)
                    .is_some_and(|p| p.page == self.page));
        }
        if self.shared.borrow().drag_names.contains(&item.data.name) {
            return false;
        }
        self.positions
            .get(&item.data.name)
            .is_some_and(|p| p.page == self.page)
    }
    fn hit(&self, x: f64, y: f64) -> Option<usize> {
        let now = glib::monotonic_time();
        self.items
            .iter()
            .rposition(|i| self.visible(i) && i.rect(now).contains(x, y))
    }
    fn raise(&mut self, at: usize) {
        let item = self.items.remove(at);
        self.items.push(item);
    }
    fn sort_by_name(&mut self) {
        self.items
            .sort_by_cached_key(|i| (i.data.label.to_lowercase(), i.data.name.clone()));
        {
            let mut shared = self.shared.borrow_mut();
            for name in self.positions.keys() {
                if shared.outputs.get(name) == Some(&self.output) {
                    shared.saved.remove(name);
                }
            }
        }
        self.page = 0;
        self.layout(true);
    }
    fn select(&mut self, selected: BTreeSet<String>) {
        self.shared.borrow_mut().selected = selected.clone();
        self.selected = selected;
        let now = glib::monotonic_time();
        for i in &mut self.items {
            i.selected.go(
                f64::from(self.selected.contains(&i.data.name)),
                now,
                160,
                motion::STANDARD,
            );
        }
    }
    fn layout(&mut self, animate: bool) {
        let mut ordered: Vec<_> = self.items.iter().map(|i| &i.data).collect();
        ordered.sort_by_cached_key(|data| (data.label.to_lowercase(), data.name.clone()));
        let names: Vec<_> = ordered.into_iter().map(|data| data.name.clone()).collect();
        self.grid.reserved = [None; 8];
        // Every screen keeps its icons clear of the widgets its own places put there.
        if let Some(app) = self.app.upgrade().filter(|app| app.cfg.wallpaper) {
            let screen = (self.geometry.0, self.geometry.1);
            let places = crate::batterywidget::places(&app, &self.output);
            let battery = crate::batterywidget::card_rect(&places[1], crate::batterywidget::SHOWN, screen, app.reserve(), crate::desk::room(&app, &self.output), crate::dock::room(&self.output), app.prefs.borrow().size_of("battery"), crate::batterywidget::opened(&self.output));
            let clock = crate::desk::rect(&app, &self.output, screen);
            let all = clock.into_iter().chain(battery).chain(crate::deskcards::rects(&app, &self.output, screen));
            for (slot, r) in self.grid.reserved.iter_mut().zip(all) {
                *slot = Some(Rect { x: r.x, y: r.y, w: r.w, h: r.h });
            }
        }
        let mut shared = self.shared.borrow_mut();
        self.positions = place_output(
            &names,
            &shared.saved,
            &shared.outputs,
            &shared.connected,
            &shared.primary,
            &self.output,
            self.grid,
        );
        let Folder { saved, outputs, .. } = &mut *shared;
        remember_output(&self.positions, saved, outputs, &self.output);
        self.saved = shared.saved.clone();
        self.baseline = self.saved.clone();
        drop(shared);
        for (name, &pos) in &self.pending_imports {
            self.saved.insert(name.clone(), pos);
        }
        self.page = self
            .page
            .min(self.positions.values().map(|p| p.page).max().unwrap_or(0));
        let now = glib::monotonic_time();
        for i in &mut self.items {
            let Some(&FreePos { x, y, .. }) = self.positions.get(&i.data.name) else {
                continue;
            };
            if animate {
                i.x.go(x, now, 180, motion::STANDARD);
                i.y.go(y, now, 180, motion::STANDARD);
            } else if (i.x.target(), i.y.target()) != (x, y) {
                // A glide already heading here keeps going.
                i.x.set(x);
                i.y.set(y);
            }
        }
    }
}


fn animate(d: &Rc<RefCell<Desktop>>) {
    sync_selection();
    animate_surface(d);
}
fn sync_selection() {
    let selected = FOLDER
        .with(|f| f.borrow().as_ref().map(|f| f.borrow().selected.clone()))
        .unwrap_or_default();
    for d in surfaces() {
        let changed = {
            let mut d = d.borrow_mut();
            if d.selected == selected {
                false
            } else {
                d.selected = selected.clone();
                let now = glib::monotonic_time();
                for i in &mut d.items {
                    i.selected.go(
                        f64::from(selected.contains(&i.data.name)),
                        now,
                        160,
                        motion::STANDARD,
                    );
                }
                true
            }
        };
        // A selection emptied elsewhere lets this surface's keyboard go. An empty selection
        // alone doesn't: a click on the bare desktop takes the keyboard (Ctrl+A, paste).
        if changed && selected.is_empty() {
            release_surface(&d);
        }
        if changed {
            animate_surface(&d);
        }
    }
}
fn animate_surface(d: &Rc<RefCell<Desktop>>) {
    let (paint, start) = {
        let Ok(mut state) = d.try_borrow_mut() else {
            return;
        };
        if state.closed {
            return;
        }
        let start = !state.ticking;
        state.ticking = true;
        (state.paint.clone(), start)
    };
    paint.queue_draw();
    if !start {
        return;
    }
    let weak = Rc::downgrade(d);
    paint.add_tick_callback(move |paint, clock| {
        let Some(d) = weak.upgrade() else {
            return glib::ControlFlow::Break;
        };
        let now = clock.frame_time();
        let busy = {
            // A nested frame may run while a callback is updating the model.
            let Ok(mut d) = d.try_borrow_mut() else {
                return glib::ControlFlow::Continue;
            };
            let busy = !d.closed
                && d.items
                    .iter()
                    .any(|i| !i.x.settled(now) || !i.y.settled(now) || !i.selected.settled(now) || !i.over.settled(now) || !i.appear.settled(now));
            if !busy {
                d.ticking = false;
            }
            busy
        };
        paint.queue_draw();
        if busy {
            glib::ControlFlow::Continue
        } else {
            glib::ControlFlow::Break
        }
    });
}
fn save(d: &Rc<RefCell<Desktop>>) {
    let snapshot = {
        let mut d = d.borrow_mut();
        if d.closed {
            return;
        }
        let shared = d.shared.clone();
        let mut f = shared.borrow_mut();
        // Commit only this surface's edits, never another surface's cached copy.
        for name in d.baseline.keys().filter(|n| !d.saved.contains_key(*n)) {
            f.saved.remove(name);
            f.outputs.remove(name);
        }
        for (name, pos) in &d.saved {
            if d.baseline.get(name) != Some(pos) {
                f.saved.insert(name.clone(), *pos);
                f.outputs.insert(name.clone(), d.output.clone());
            }
        }
        d.baseline = d.saved.clone();
        (f.saved.clone(), f.outputs.clone())
    };
    TO_WRITE.with(|p| *p.borrow_mut() = Some(snapshot));
    if WRITING.replace(true) {
        return;
    }
    glib::spawn_future_local(async {
        while let Some((positions, outputs)) = TO_WRITE.with(|p| p.borrow_mut().take()) {
            let result =
                gio::spawn_blocking(move || write_state(&state_path(), &positions, &outputs)).await;
            if !matches!(result, Ok(Ok(()))) {
                eprintln!("digit: desktop icon positions could not be saved: {result:?}");
            }
        }
        WRITING.set(false);
    });
}

fn watch_folder(shared: &Rc<RefCell<Folder>>, folder: &Path) {
    if shared.borrow().monitor.is_some() {
        return;
    }
    let Ok(monitor) = gio::File::for_path(folder)
        .monitor_directory(gio::FileMonitorFlags::WATCH_MOVES, gio::Cancellable::NONE)
    else {
        return;
    };
    let weak = Rc::downgrade(shared);
    let folder = folder.to_owned();
    monitor.connect_changed(move |monitor, file, _, event| {
        let Some(shared) = weak.upgrade() else { return };
        let path = file.path();
        let cancel = path.as_ref() == Some(&folder)
            && matches!(
                event,
                gio::FileMonitorEvent::Deleted
                    | gio::FileMonitorEvent::MovedOut
                    | gio::FileMonitorEvent::Unmounted
            );
        if cancel {
            shared.borrow_mut().monitor.take();
            monitor.cancel();
        }
        if shared.borrow().pending.is_some() {
            return;
        }
        let weak = Rc::downgrade(&shared);
        let id = glib::timeout_add_local_once(Duration::from_millis(100), move || {
            if let Some(shared) = weak.upgrade() {
                shared.borrow_mut().pending.take();
                if let Some(d) = surfaces().first() {
                    refresh(d);
                }
            }
        });
        shared.borrow_mut().pending = Some(id);
    });
    shared.borrow_mut().monitor = Some(monitor);
    if !FOLLOWING.replace(true) {
        // A folder given a color in Dolphin changes inside, where the watch doesn't look.
        kit::foldericon::follow(|files| {
            let d = surfaces().first().cloned();
            if let Some(d) = d && files.iter().any(|f| f.parent().and_then(|p| p.path()).is_some_and(|p| p == d.borrow().folder)) {
                refresh(&d);
            }
        });
    }
}
thread_local! {
    static FOLLOWING: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// Counts icon theme and accent changes: icons made before one aren't kept.
    static ICON_LOOK: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// The accent changed: folders are drawn in it.
pub fn restyle() {
    ICON_LOOK.set(ICON_LOOK.get() + 1);
    if let Some(d) = surfaces().first() {
        refresh(d);
    }
}

fn refresh(d: &Rc<RefCell<Desktop>>) {
    let (shared, folder) = {
        let d = d.borrow();
        (d.shared.clone(), d.folder.clone())
    };
    if surfaces().iter().any(|d| {
        let d = d.borrow();
        d.drag.is_some() || d.rubber.is_some() || d.importing
    }) {
        shared.borrow_mut().dirty = true;
        return;
    }
    if shared.borrow().loading {
        shared.borrow_mut().dirty = true;
        return;
    }
    let read_state = !shared.borrow().ready;
    shared.borrow_mut().loading = true;
    let weak = Rc::downgrade(&shared);
    glib::spawn_future_local(async move {
        // One directory scan per refresh, irrespective of the number of outputs.
        let result = gio::spawn_blocking(move || {
            let state = if read_state {
                decode_state(&std::fs::read(state_path()).unwrap_or_default()).unwrap_or_default()
            } else {
                Default::default()
            };
            (scan(&folder), state, folder)
        })
        .await;
        let Some(shared) = weak.upgrade() else { return };
        if !FOLDER.with(|f| f.borrow().as_ref().is_some_and(|f| Rc::ptr_eq(f, &shared))) {
            return;
        }
        // A drag/import may have started while the worker was scanning. Its
        // reservations and selection are newer than that snapshot.
        if surfaces().iter().any(|d| {
            let d = d.borrow();
            d.drag.is_some() || d.rubber.is_some() || d.importing
        }) {
            let mut f = shared.borrow_mut();
            f.loading = false;
            f.dirty = true;
            return;
        }
        if let Ok((Ok(files), (saved, outputs), folder)) = result {
            {
                let mut f = shared.borrow_mut();
                if !f.ready {
                    f.saved = saved;
                    f.outputs = outputs;
                    f.ready = true;
                }
                let names: BTreeSet<_> = files.iter().map(|f| f.name.clone()).collect();
                f.selected.retain(|n| names.contains(n));
                f.saved.retain(|n, _| names.contains(n));
                f.outputs.retain(|n, _| names.contains(n));
                f.files = files.clone();
            }
            let first = shared.borrow().monitor.is_none();
            watch_folder(&shared, &folder);
            for d in surfaces() {
                materialize(d, files.clone()).await;
            }
            // Close the scan/watch race just once when starting the folder watch.
            if first && shared.borrow().monitor.is_some() {
                shared.borrow_mut().dirty = true;
            }
        } else {
            eprintln!("digit: desktop folder could not be read");
        }
        let again = {
            let mut f = shared.borrow_mut();
            f.loading = false;
            std::mem::take(&mut f.dirty)
        };
        if again && let Some(d) = surfaces().first() {
            refresh(d);
        }
    });
}

async fn materialize(d: Rc<RefCell<Desktop>>, files: Vec<FileData>) {
    if d.borrow().closed {
        return;
    }
    let Some(app) = d.borrow().app.upgrade() else {
        return;
    };
    let paint = d.borrow().paint.clone();
    let scale = paint.scale_factor().max(1);
    let theme = gtk::IconTheme::for_display(&paint.display());
    let accent = kit::style::ink().accent;
    let pictures = app.prefs.borrow().desktop_thumbnails;
    let mut folders: HashMap<kit::folder::Look, gdk::Texture> = HashMap::new();
    let mut items = Vec::with_capacity(files.len());
    for (n, data) in files.into_iter().enumerate() {
        let icon = data
            .icon
            .as_deref()
            .and_then(|i| gio::Icon::for_string(i).ok())
            .unwrap_or_else(|| {
                gio::ThemedIcon::new(if data.directory {
                    "folder"
                } else {
                    "text-x-generic"
                })
                .upcast()
            });
        // Folders are drawn like the ones in Files, in the accent color or their own.
        let drawn = data.folder.and_then(|look| {
            if !folders.contains_key(&look) {
                folders.insert(look, look.texture(&accent, ICON * scale)?);
            }
            folders.get(&look).cloned()
        });
        let drawn = drawn.or_else(|| thumbs::have(&data, ICON * scale).filter(|_| pictures));
        let icon: gdk::Paintable = match drawn {
            Some(texture) => texture.upcast(),
            None => theme
                .lookup_by_gicon(
                    &icon,
                    ICON,
                    scale,
                    gtk::TextDirection::Ltr,
                    gtk::IconLookupFlags::empty(),
                )
                .upcast(),
        };
        let label = draw::layout(&paint, &app.cfg, &data.label, 13.0, Face::Text(520));
        label.set_width((CELL_W - 2 * LABEL_INSET) * pango::SCALE);
        label.set_height(-2);
        label.set_wrap(pango::WrapMode::WordChar);
        label.set_ellipsize(pango::EllipsizeMode::End);
        label.set_alignment(pango::Alignment::Center);
        items.push(Item {
            data,
            icon,
            label,
            x: Tween::still(0.0),
            y: Tween::still(0.0),
            selected: Tween::still(0.0),
            over: Tween::still(0.0),
            appear: Tween::still(1.0),
        });
        if n % 24 == 23 {
            glib::timeout_future(Duration::from_millis(1)).await;
        }
        if d.borrow().closed {
            return;
        }
    }
    let previous = {
        let mut state = d.borrow_mut();
        // An interaction begun while metadata was loading must not be overwritten.
        if state.drag.is_none() && state.rubber.is_none() && !state.importing {
            let order: BTreeMap<_, _> = state
                .items
                .iter()
                .enumerate()
                .map(|(n, i)| (i.data.name.clone(), n))
                .collect();
            items.sort_by_key(|i| order.get(&i.data.name).copied().unwrap_or(usize::MAX));
            // Metadata refresh must not restart selection from zero
            // just after replacing the drag preview with real items.
            let selection: BTreeMap<_, _> = state
                .items
                .iter()
                .map(|i| (i.data.name.clone(), i.selected))
                .collect();
            // Positions carry over too, with any glide in flight: the rescan that follows a
            // drop must not cut the icon's move beside a widget short.
            let carried: BTreeMap<_, _> = state.items.iter().map(|i| (i.data.name.clone(), (i.x, i.y, i.appear))).collect();
            // A file only renamed, here or elsewhere, is no new one: one whose old name is gone.
            let names: std::collections::BTreeSet<&str> = items.iter().map(|i| i.data.name.as_str()).collect();
            let renamed: std::collections::BTreeSet<FileId> =
                state.items.iter().filter(|i| i.data.id.1 != 0 && !names.contains(i.data.name.as_str())).map(|i| i.data.id).collect();
            // A file new since the last read (copied, pasted, made, put back) grows in where
            // it lands; what the first read finds is simply there.
            let grow = std::mem::replace(&mut state.scanned, true) && !motion::reduced();
            let now = glib::monotonic_time();
            for item in &mut items {
                if let Some(selected) = selection.get(&item.data.name) {
                    item.selected = *selected;
                }
                match carried.get(&item.data.name) {
                    Some(&(x, y, appear)) => (item.x, item.y, item.appear) = (x, y, appear),
                    None if grow && !renamed.contains(&item.data.id) => {
                        item.appear = Tween::still(0.0);
                        item.appear.go(1.0, now, 420, motion::SETTLE);
                    }
                    None => {}
                }
            }
            // Keep the icon an unchanged item already shows: a fresh themed icon loads on
            // its first frame, and every file icon blinked whenever the folder changed.
            let shown: BTreeMap<_, _> = state
                .items
                .iter()
                .map(|i| (i.data.name.clone(), (i.data.icon.clone(), i.data.directory, i.data.stamp, i.icon.clone())))
                .collect();
            let same_look = std::mem::replace(&mut state.icon_look, ICON_LOOK.get()) == ICON_LOOK.get();
            for item in items.iter_mut().filter(|_| same_look) {
                if let Some((icon, directory, stamp, paintable)) = shown.get(&item.data.name)
                    && *icon == item.data.icon
                    && *directory == item.data.directory
                    && !item.data.directory
                    && (item.data.media.is_none() || *stamp == item.data.stamp)
                {
                    item.icon = paintable.clone();
                }
            }
            // Only confirmed absence releases outgoing MOVE suppression.
            let present: BTreeSet<_> = items.iter().map(|i| i.data.name.clone()).collect();
            state
                .shared
                .borrow_mut()
                .moved_out
                .retain(|name| present.contains(name));
            state
                .pending_imports
                .retain(|name, _| !present.contains(name));
            let previous = std::mem::replace(&mut state.items, items);
            let names: BTreeSet<_> = state.items.iter().map(|i| i.data.name.clone()).collect();
            let selected = state
                .shared
                .borrow()
                .selected
                .intersection(&names)
                .cloned()
                .collect();
            state.select(selected);
            state.layout(false);
            previous
        } else {
            state.shared.borrow_mut().dirty = true;
            items
        }
    };
    drop(previous);
    if pictures {
        // Only now that the files are on the desktop to take theirs.
        let files: Vec<FileData> = d.borrow().items.iter().map(|i| i.data.clone()).collect();
        thumbs::want(&files, ICON * scale);
    }
    preview::validate(&d);
    save(&d);
    animate(&d);
    let rename_ready = {
        let mut state = d.borrow_mut();
        let pending = state.rename_pending.clone();
        if let Some(name) = pending.filter(|name| {
            state.drag.is_none()
                && state.rubber.is_none()
                && state.items.iter().any(|i| &i.data.name == name)
        }) {
            state.rename_pending = None;
            if let Some(pos) = state.positions.get(&name) {
                state.page = pos.page;
            }
            state.select([name].into_iter().collect());
            true
        } else {
            false
        }
    };
    if rename_ready {
        rename(&d);
    }
}

fn open(app: Option<&Rc<App>>, data: &FileData) {
    if data.directory {
        show_files(&data.path);
    } else if data.launcher && !data.trusted {
        if let Some(app) = app {
            app.request(crate::app::Peek::Note { text: format!("{} isn't trusted. Choose Allow Launching from its menu to run it", data.label) });
        }
    } else if data.launcher {
        let path = data.path.clone();
        glib::spawn_future_local(async move {
            // Desktop-entry parsing can touch disk; launch is done through GIO, never a shell.
            if let Some(info) = gio_unix::DesktopAppInfo::from_filename(path)
                && let Err(e) = info.launch(&[], gio::AppLaunchContext::NONE)
            {
                eprintln!("digit: desktop launcher: {e}");
            }
        });
    } else {
        let uri = gio::File::for_path(&data.path).uri();
        gio::AppInfo::launch_default_for_uri_async(
            &uri,
            gio::AppLaunchContext::NONE,
            gio::Cancellable::NONE,
            |r| {
                if let Err(e) = r {
                    eprintln!("digit: desktop open: {e}");
                }
            },
        );
    }
}
fn desktop_folder() -> PathBuf {
    glib::user_special_dir(glib::UserDirectory::Desktop).unwrap_or_else(|| glib::home_dir().join("Desktop"))
}
pub fn show_files(path: &Path) {
    let argv: [&std::ffi::OsStr; 2] = ["digit-files".as_ref(), path.as_os_str()];
    if let Err(e) = gio::Subprocess::newv(&argv, gio::SubprocessFlags::NONE) {
        eprintln!("digit: open Files: {e}");
    }
}
/// Quick Look in Files for the selection, grown out of its icon. With one file selected the
/// card steps on to the others on this screen too, in reading order. Once it closes, the
/// desktop takes the keyboard back for the selection.
fn quick_look(d: &Rc<RefCell<Desktop>>) {
    let (paths, at, from, output) = {
        let state = d.borrow();
        let now = glib::monotonic_time();
        let mut shown: Vec<_> = state.items.iter().filter(|i| state.visible(i)).map(|i| (i.rect(now), i)).collect();
        shown.sort_by(|(a, _), (b, _)| a.y.total_cmp(&b.y).then(a.x.total_cmp(&b.x)));
        if state.selected.len() > 1 {
            shown.retain(|(_, i)| state.selected.contains(&i.data.name));
        }
        let Some(at) = shown.iter().position(|(_, i)| state.selected.contains(&i.data.name)) else {
            return;
        };
        let r = shown[at].0;
        let from = format!("{},{},{ICON},{ICON}", r.x + f64::from(CELL_W - ICON) / 2.0, r.y);
        let paths: Vec<PathBuf> = shown.iter().map(|(_, i)| i.data.path.clone()).collect();
        (paths, at.to_string(), from, state.monitor.connector())
    };
    let mut argv: Vec<&std::ffi::OsStr> = vec!["digit-files".as_ref(), "--look".as_ref(), "--at".as_ref(), at.as_ref(), "--from".as_ref(), from.as_ref()];
    if let Some(output) = output.as_deref() {
        argv.extend::<[&std::ffi::OsStr; 2]>(["--output".as_ref(), output.as_ref()]);
    }
    argv.push("--".as_ref());
    argv.extend(paths.iter().map(|p| p.as_os_str()));
    match gio::Subprocess::newv(&argv, gio::SubprocessFlags::STDOUT_PIPE) {
        // Files tells how the card went (see `reclaims_after_look`) as it closes: as this
        // process's exit status when Files was running already, or, when this process became
        // Files and stays on for its windows, as a line on its output. Whichever comes first.
        Ok(look) => {
            let weak = Rc::downgrade(d);
            let told = Cell::new(false);
            let went: Rc<dyn Fn(Option<i32>)> = Rc::new(move |status| {
                if !told.replace(true)
                    && reclaims_after_look(status)
                    && let Some(d) = weak.upgrade()
                    && !d.borrow().closed
                {
                    reclaim_keyboard(&d);
                }
            });
            if let Some(out) = look.stdout_pipe() {
                let lines = gio::DataInputStream::new(&out);
                let went = went.clone();
                lines.read_line_utf8_async(glib::Priority::DEFAULT, gio::Cancellable::NONE, glib::clone!(#[strong] lines, move |line| {
                    if let Some(status) = line.ok().flatten().and_then(|l| l.trim().parse().ok()) {
                        went(Some(status));
                    }
                    // Nothing more is read: Files writes nothing else there.
                    let _ = lines.close(gio::Cancellable::NONE);
                }));
            }
            let ended = look.clone();
            look.wait_async(gio::Cancellable::NONE, move |_| went(ended.has_exited().then(|| ended.exit_status())));
        }
        Err(e) => eprintln!("digit: Quick Look: {e}"),
    }
}

/// Whether the desktop takes the keyboard back after Quick Look went as `status`: not when
/// the card opened what it showed (10), which takes the keyboard itself, or when a newer card
/// took its place (11). A close (0), and a crash too, leave it to the desktop.
fn reclaims_after_look(status: Option<i32>) -> bool {
    !matches!(status, Some(10 | 11))
}

/// Whether `at` is on a screen of `geometry` (width, height, …): a release under the button's
/// grab can come from past its edge.
fn on_screen(at: (f64, f64), geometry: (i32, i32, i32)) -> bool {
    (0.0..f64::from(geometry.0)).contains(&at.0) && (0.0..f64::from(geometry.1)).contains(&at.1)
}

/// Whether the pointer went from `start` to `end` far enough to be a drag, not a click.
fn flicked(start: (f64, f64), end: (f64, f64), threshold: f64) -> bool {
    (end.0 - start.0).hypot(end.1 - start.1) >= threshold
}

/// Whether the compositor's cancel, `since` microseconds after the drag started, refused it
/// for starting late: in a quick flick the button is already up when GTK hands the drag over,
/// and Hyprland cancels it at once with an error. Escape and drops nothing takes give other
/// reasons, and a drop already made here keeps its place anyway.
fn refused(reason: gdk::DragCancelReason, end: DragEnd, since: i64) -> bool {
    reason == gdk::DragCancelReason::Error && end == DragEnd::Active && since < 500_000
}
fn reveal_file(path: &Path) {
    let argv: [&std::ffi::OsStr; 3] = [
        "digit-files".as_ref(),
        "--select".as_ref(),
        path.as_os_str(),
    ];
    if let Err(e) = gio::Subprocess::newv(&argv, gio::SubprocessFlags::NONE) {
        eprintln!("digit: show in Files: {e}");
    }
}
fn controllers(d: &Rc<RefCell<Desktop>>, paint: &Paint) {
    let click = gtk::GestureClick::new();
    click.set_button(0);
    // Capture selection and the grab point before DragSource sees the press.
    click.set_propagation_phase(gtk::PropagationPhase::Capture);
    let weak = Rc::downgrade(d);
    click.connect_pressed(move |g, n, x, y| {
        let Some(d) = weak.upgrade() else { return };
        preview::close(&d);
        let button = g.current_button();
        if button != 1 && button != 3 {
            return;
        }
        cancel_pending_drag(&d);
        d.borrow_mut().pointer_down = button == 1;
        let ctrl = g
            .current_event_state()
            .contains(gdk::ModifierType::CONTROL_MASK);
        let (interval, distance) = gtk::Settings::default()
            .map(|s| {
                (
                    s.gtk_double_click_time() as i64 * 1000,
                    s.gtk_double_click_distance() as f64,
                )
            })
            .unwrap_or((400_000, 5.0));
        let now = glib::monotonic_time();
        let (on_icon, open_file) = {
            let Ok(mut state) = d.try_borrow_mut() else {
                return;
            };
            let at = state.hit(x, y);
            let double = button == 1
                && !ctrl
                && at.is_some_and(|i| {
                    n == 2
                        || state.last_click.as_ref().is_some_and(|last| {
                            last.follows(&state.items[i].data.name, now, (x, y), interval, distance)
                        })
                });
            state.last_click = if button == 1 && !ctrl && !double {
                at.map(|i| ClickRecord {
                    name: state.items[i].data.name.clone(),
                    time: now,
                    point: (x, y),
                })
            } else {
                None
            };
            let mut selected = state.selected.clone();
            match at {
                Some(i) => {
                    let name = state.items[i].data.name.clone();
                    if ctrl && button == 1 {
                        if !selected.remove(&name) {
                            selected.insert(name);
                        }
                    } else if !selected.contains(&name) || double {
                        selected.clear();
                        selected.insert(name);
                    }
                }
                None => selected.clear(),
            }
            state.select(selected);
            let open_file = double
                .then(|| at.map(|i| state.items[i].data.clone()))
                .flatten();
            if let Some(at) = at {
                state.raise(at);
            }
            (at.is_some(), open_file)
        };
        animate(&d);
        focus_desktop(&d, true);
        if button == 3 {
            g.set_state(gtk::EventSequenceState::Claimed);
            // On a widget: the desktop's menu, the widget's settings at its top.
            let widget = (!on_icon).then(|| widget_at(&d, x, y)).flatten();
            menu(&d, on_icon, x, y, widget);
        } else if let Some(file) = open_file {
            release_keyboard();
            let app = d.borrow().app.upgrade();
            open(app.as_ref(), &file);
        } else if button == 1 && n == 1 && on_icon {
            arm_drag(&d, x, y);
        }
    });
    paint.add_controller(click);

    // Motion has no threshold and does not claim a gesture. Once Wayland takes
    // the pointer grab, use drop-target motion for the local Hyprland visual.
    let motion = gtk::EventControllerMotion::new();
    motion.set_propagation_phase(gtk::PropagationPhase::Capture);
    let weak = Rc::downgrade(d);
    motion.connect_enter(move |controller, x, y| {
        if let Some(d) = weak.upgrade() {
            preview::motion(&d, Some((x, y)), controller.current_event_state());
        }
    });
    let weak = Rc::downgrade(d);
    motion.connect_motion(move |controller, x, y| {
        let Some(d) = weak.upgrade() else { return };
        preview::motion(&d, Some((x, y)), controller.current_event_state());
        if !controller
            .current_event_state()
            .contains(gdk::ModifierType::BUTTON1_MASK)
        {
            cancel_pending_drag(&d);
            return;
        }
        let pending = d
            .borrow()
            .drag
            .as_ref()
            .is_some_and(|drag| drag.system.is_none());
        if pending {
            move_drag(&d, x, y);
        }
    });
    let weak = Rc::downgrade(d);
    motion.connect_leave(move |_| {
        if let Some(d) = weak.upgrade() {
            preview::motion(&d, None, gdk::ModifierType::empty());
        }
    });
    paint.add_controller(motion);

    // GestureClick stops recognizing a click at the threshold, even if the
    // button is released before DragSource actually starts. Observe that release
    // independently so a quick small movement cannot leave icons displaced.
    let release = gtk::EventControllerLegacy::new();
    release.set_propagation_phase(gtk::PropagationPhase::Capture);
    let weak = Rc::downgrade(d);
    release.connect_event(move |_, event| {
        if event.event_type() == gdk::EventType::ButtonRelease
            && let Some(d) = weak.upgrade()
        {
            d.borrow_mut().pointer_down = false;
            // Let go before GTK handed the drag over: a quick flick still moves the icons, when
            // it ends on this screen. Past its edge, they stay where they were.
            if let Some((x, y)) = event.position() {
                let moved = d.borrow().drag.as_ref().is_some_and(|drag| {
                    let threshold = gtk::Settings::default().map_or(8, |s| s.gtk_dnd_drag_threshold()) as f64;
                    drag.system.is_none() && flicked(drag.movement.start, (x, y), threshold)
                }) && on_screen((x, y), d.borrow().geometry);
                if moved {
                    drop_here(&d, x, y);
                }
            }
            cancel_pending_drag(&d);
            acquire_after_release(&d);
        }
        glib::Propagation::Proceed
    });
    paint.add_controller(release);

    let band = gtk::GestureDrag::new();
    let weak = Rc::downgrade(d);
    band.connect_drag_begin(move |g, x, y| {
        let Some(d) = weak.upgrade() else { return };
        let primary = g.current_button() == 1;
        let additive = g
            .current_event_state()
            .contains(gdk::ModifierType::CONTROL_MASK);
        let denied = {
            let Ok(mut state) = d.try_borrow_mut() else {
                return;
            };
            state.rubber = begin_band(
                state.hit(x, y).is_some(),
                primary,
                state.drag.is_some(),
                (x, y),
                state.selected.clone(),
                additive,
            );
            state.rubber.is_none()
        };
        if denied {
            // GTK emits drag-end from this call. The model must already be free.
            g.set_state(gtk::EventSequenceState::Denied);
        }
    });
    let weak = Rc::downgrade(d);
    band.connect_drag_update(move |_, dx, dy| {
        let Some(d) = weak.upgrade() else { return };
        let Ok(mut state) = d.try_borrow_mut() else {
            return;
        };
        let Some(r) = state.rubber.as_mut() else {
            return;
        };
        r.end = (r.start.0 + dx, r.start.1 + dy);
        let rect = Rect::between(r.start, r.end);
        let initial = r.initial.clone();
        let additive = r.additive;
        let now = glib::monotonic_time();
        let items: Vec<_> = state
            .items
            .iter()
            .filter(|i| state.visible(i))
            .map(|i| (i.data.name.clone(), i.rect(now)))
            .collect();
        let selected = rubber_select(rect, &items, &initial, additive);
        state.select(selected);
        drop(state);
        animate(&d);
        focus_desktop(&d, true);
    });
    let weak = Rc::downgrade(d);
    band.connect_drag_end(move |_, _, _| {
        if let Some(d) = weak.upgrade() {
            end_band(&d, false);
        }
    });
    let weak = Rc::downgrade(d);
    band.connect_cancel(move |_, _| {
        if let Some(d) = weak.upgrade() {
            end_band(&d, true);
        }
    });
    paint.add_controller(band);

    let source = gtk::DragSource::new();
    // MOVE must remain offered: Hyprland may select it even for a local drag.
    source.set_actions(gdk::DragAction::COPY | gdk::DragAction::MOVE);
    let weak = Rc::downgrade(d);
    source.connect_prepare(move |_, _, _| {
        let d = weak.upgrade()?;
        let content = {
            let mut state = d.try_borrow_mut().ok()?;
            let drag = state.drag.as_ref()?;
            let name = drag.anchor.clone();
            let content = drag.content.clone();
            if !state.selected.contains(&name) {
                state.select([name.clone()].into_iter().collect());
            }
            let selected = state.selected.clone();
            state.items.sort_by_key(|i| selected.contains(&i.data.name));
            let at = state.items.iter().position(|i| i.data.name == name)?;
            state.raise(at);
            content
        };
        // Capture the current selection tween and pixel phase. Icon textures and
        // Pango layouts were warmed on press; no file IO or texture render here.
        let (preview, hotspot) = make_preview(&d, true)?;
        let previous = {
            let mut state = d.borrow_mut();
            let drag = state.drag.as_mut()?;
            drag.hotspot = hotspot;
            std::mem::replace(&mut drag.preview, preview.clone())
        };
        drop(previous);
        Some(content)
    });
    let weak = Rc::downgrade(d);
    source.connect_drag_begin(move |_, system| {
        let Some(d) = weak.upgrade() else { return };
        let (preview, hotspot, local) = {
            let mut state = d.borrow_mut();
            let Some(drag) = state.drag.as_mut() else {
                return;
            };
            drag.system = Some(system.clone());
            drag.started = glib::monotonic_time();
            // A drag starts over the desktop: keep drawing the items here from the first
            // frame, instead of hiding them until the drop target's enter arrives a frame
            // or two later and showing them again, which blinked every dragged icon.
            if drag.local_preview {
                drag.over_desktop = true;
            }
            let preview = (drag.preview.clone(), drag.hotspot, drag.local_preview);
            state.last_click = None;
            preview
        };
        // The shared helper also repairs Hyprland's offset after GPU attaches;
        // merely setting GDK's hotspot before the frame cannot survive those.
        let mut picture = Some(kit::drag::set_icon(system, &preview, hotspot));
        if local && let Some(picture) = &picture {
            // Over the desktop the native visual stays empty (see desktop_drag_target).
            picture.set_paintable(Some(&clear_texture()));
        }
        let previous = {
            let mut state = d.borrow_mut();
            state
                .drag
                .as_mut()
                .and_then(|drag| std::mem::replace(&mut drag.visual, picture.take()))
        };
        drop(previous);
        drop(picture);
        let weak = Rc::downgrade(&d);
        system.connect_drop_performed(move |system| {
            if let Some(d) = weak.upgrade() {
                drag_event(&d, system, DragEvent::Performed);
            }
        });
        let weak = Rc::downgrade(&d);
        system.connect_dnd_finished(move |system| {
            let moved = system.selected_action() == gdk::DragAction::MOVE;
            if let Some(d) = weak.upgrade() {
                drag_event(&d, system, DragEvent::Finished { moved });
            }
        });
        let weak = Rc::downgrade(&d);
        system.connect_cancel(move |system, reason| {
            if let Some(d) = weak.upgrade() {
                // Refused as it started: the button was already up when the drag reached
                // the compositor. The icons stay where they were let go, not where they began.
                let refused = {
                    let state = d.borrow();
                    state.drag.as_ref().filter(|drag| drag.system.as_ref() == Some(system)).and_then(|drag| {
                        refused(reason, drag.end, glib::monotonic_time() - drag.started).then_some(drag.pointer)
                    })
                };
                if let Some((x, y)) = refused {
                    land(&d, x, y);
                }
                drag_event(&d, system, DragEvent::Cancel);
            }
        });
        animate(&d);
    });
    let weak = Rc::downgrade(d);
    source.connect_drag_end(move |_, system, _| {
        // URI targets own transfers. Never delete on delete_data (also true for
        // local repositioning and for a handled cancellation). GDK decides end.
        if let Some(d) = weak.upgrade() {
            drag_event(&d, system, DragEvent::SourceEnd);
        }
    });
    let weak = Rc::downgrade(d);
    source.connect_drag_cancel(move |_, system, _| {
        if let Some(d) = weak.upgrade() {
            // Also covers GtkDragSource::drag_cancel(), which bypasses GDK cancel.
            drag_event(&d, system, DragEvent::Cancel);
        }
        true // Direct restoration; suppress GTK's separate failure animation.
    });
    paint.add_controller(source);

    let target = gtk::DropTarget::new(
        gdk::FileList::static_type(),
        gdk::DragAction::COPY | gdk::DragAction::MOVE,
    );
    let weak = Rc::downgrade(d);
    target.connect_enter(move |target, x, y| {
        let Some(d) = weak.upgrade() else { return gdk::DragAction::empty() };
        preview::external_drag(&d);
        if let Some(source) = own_source(target) {
            cross_motion(&d, &source, x, y);
            aim(&d, Some((x, y)));
            return gdk::DragAction::MOVE;
        }
        gdk::DragAction::COPY
    });
    let weak = Rc::downgrade(d);
    target.connect_motion(move |target, x, y| {
        let Some(d) = weak.upgrade() else {
            return gdk::DragAction::empty();
        };
        let own = own_source(target);
        if let Some(source) = &own {
            cross_motion(&d, source, x, y);
        }
        aim(&d, Some((x, y)));
        if own.is_some() {
            gdk::DragAction::MOVE
        } else {
            // We own the transfer; reporting COPY prevents source-side deletion on failure
            // and preserves the original for cross-filesystem copies.
            gdk::DragAction::COPY
        }
    });
    let weak = Rc::downgrade(d);
    target.connect_leave(move |_| {
        if let Some(d) = weak.upgrade() {
            d.borrow_mut().preview.dropping = false;
            aim(&d, None);
            leave_desktop(&d);
        }
    });
    let weak = Rc::downgrade(d);
    target.connect_drop(move |target, value, x, y| {
        let Some(d) = weak.upgrade() else {
            return false;
        };
        let Ok(list) = value.get::<gdk::FileList>() else {
            return false;
        };
        let folder = folder_at(&d, x, y);
        d.borrow_mut().preview.dropping = false;
        aim(&d, None);
        if let Some(source) = own_source(target) {
            match folder {
                Some(folder) => drop_into(&d, &source, folder),
                None => finish_cross_drag(&d, &source, x, y),
            }
            return true;
        }
        let uris: Vec<_> = list.files().iter().map(|f| f.uri().to_string()).collect();
        if uris.is_empty() {
            return false;
        }
        let keep = kit::drag::keeps(target.current_drop());
        if let Some(folder) = folder {
            move_into(&d, uris, Vec::new(), folder, keep);
            return true;
        }
        import_drop(&d, uris, (x, y), keep, false, |_| {});
        true
    });
    paint.add_controller(target);

    let keys = gtk::EventControllerKey::new();
    let weak = Rc::downgrade(d);
    keys.connect_key_pressed(move |_, key, _, mods| {
        let Some(d) = weak.upgrade() else {
            return glib::Propagation::Proceed;
        };
        {
            let mut desktop = d.borrow_mut();
            if !desktop.keyboard || desktop.renaming.is_some() {
                desktop.sequence = Default::default();
                return glib::Propagation::Proceed;
            }
            if mods.intersects(gtk::accelerator_get_default_mod_mask()) {
                desktop.sequence = Default::default();
            } else if desktop.sequence.press(key.to_lower(), glib::monotonic_time())
                && let Some(app) = desktop.app.upgrade()
            {
                app.wallpapers.reveal(&desktop.output, app.prefs.borrow().desktop_motion);
            }
        }
        match key {
            gdk::Key::Return | gdk::Key::KP_Enter => {
                let files = selected_files(&d);
                release_keyboard();
                let app = d.borrow().app.upgrade();
                files.iter().for_each(|f| open(app.as_ref(), f));
            }
            gdk::Key::Delete | gdk::Key::KP_Delete => {
                trash(&d, selected_files(&d).into_iter().map(|f| f.path).collect());
            }
            gdk::Key::F2 => rename(&d),
            gdk::Key::space if !mods.intersects(gdk::ModifierType::CONTROL_MASK | gdk::ModifierType::ALT_MASK) => quick_look(&d),
            gdk::Key::z | gdk::Key::Z if mods.contains(gdk::ModifierType::CONTROL_MASK) => undo(&d),
            gdk::Key::c | gdk::Key::C if mods.contains(gdk::ModifierType::CONTROL_MASK) => {
                let paint = d.borrow().paint.clone();
                clip(&paint, &selected_files(&d), false);
            }
            gdk::Key::x | gdk::Key::X if mods.contains(gdk::ModifierType::CONTROL_MASK) => {
                let paint = d.borrow().paint.clone();
                clip(&paint, &selected_files(&d), true);
            }
            gdk::Key::v | gdk::Key::V if mods.contains(gdk::ModifierType::CONTROL_MASK) => {
                let at = paste_spot(&d);
                paste(&d, at);
            }
            gdk::Key::Escape => {
                preview::close(&d);
                cancel_drag(&d);
                {
                    let mut state = d.borrow_mut();
                    state.rubber = None;
                    state.select(BTreeSet::new());
                }
                animate(&d);
            }
            gdk::Key::a | gdk::Key::A if mods.contains(gdk::ModifierType::CONTROL_MASK) => select_all(&d),
            _ => return glib::Propagation::Proceed,
        }
        glib::Propagation::Stop
    });
    paint.add_controller(keys);

    let scroll = gtk::EventControllerScroll::new(
        gtk::EventControllerScrollFlags::VERTICAL | gtk::EventControllerScrollFlags::DISCRETE,
    );
    let weak = Rc::downgrade(d);
    let last = Cell::new(0_i64);
    scroll.connect_scroll(move |_, _, dy| {
        let Some(d) = weak.upgrade() else {
            return glib::Propagation::Proceed;
        };
        let Ok(mut state) = d.try_borrow_mut() else {
            return glib::Propagation::Proceed;
        };
        let max = state.positions.values().map(|p| p.page).max().unwrap_or(0);
        let now = glib::monotonic_time();
        if max == 0 || state.drag.is_some() || state.rubber.is_some() || now - last.get() < 180_000
        {
            return glib::Propagation::Proceed;
        }
        if dy > 0.0 {
            state.page = (state.page + 1).min(max);
        } else if dy < 0.0 {
            state.page = state.page.saturating_sub(1);
        }
        last.set(now);
        state.select(BTreeSet::new());
        drop(state);
        preview::close(&d);
        animate(&d);
        glib::Propagation::Stop
    });
    paint.add_controller(scroll);
}

#[cfg(test)]
mod tests;
