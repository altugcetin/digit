use crate::app::App;
use crate::compositor;
use crate::draw::{self, Face};
use crate::feel::{self, Feel};
use crate::wallpaper;
use gtk::subclass::prelude::*;
use gtk::{cairo, gdk, gio, glib, graphene, gsk, pango, prelude::*};
use gtk4_layer_shell::{Edge, KeyboardMode, Layer, LayerShell};
use kit::motion::{self, Tween};
use kit::palette::Rgb;
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::rc::{Rc, Weak};
use std::time::Duration;

mod styles;
use styles::{DECK_CARD, FAN_CARD, Fan, SHADE, Style};

const BIG_H: f64 = 440.0;
const SMALL_W: f64 = 176.0;
const SMALL_H: f64 = 384.0;
const GAP: f64 = 14.0;
const BAR_H: f64 = 46.0;
const CHIP: f64 = 30.0;
/// The size grid pictures are made in, and how wide a cell wants to be.
const GRID_W: f64 = 320.0;
const GRID_H: f64 = 180.0;
const CELL: f64 = 236.0;
const GRID_GAP: f64 = 12.0;
/// The grid's panel: its widest and highest, its inside margin and the room its bar takes.
const PANEL: (f64, f64) = (1320.0, 860.0);
const PANEL_R: f64 = 28.0;
const INSET: f64 = 18.0;
const HEAD: f64 = BAR_H + 16.0;
/// What the row of slanted pictures takes up, its bar and caption with it.
const BAND: f64 = 640.0;
const BIG_NEIGHBORS: usize = 2;
const SIDE_NEIGHBORS: usize = 7;
const WORKERS: usize = 2;
const BORN: i64 = 240_000;

/// What may stay resident, in loading order. Check again when a worker
/// returns: the same picture may still be visible but only at a smaller size.
#[derive(Default)]
struct Previews(Vec<(String, &'static str)>);

impl Previews {
    /// `grid`: the pictures in view there, or in the filmstrip, if that's what shows.
    fn new(items: &[String], pointed: usize, grid: Option<std::ops::Range<usize>>, style: Style) -> Self {
        let mut wanted = Vec::new();
        if let Some(seen) = grid {
            wanted.extend(seen.filter_map(|i| Some((items.get(i)?.clone(), "grid"))));
        } else {
            let first = pointed.saturating_sub(SIDE_NEIGHBORS);
            let end = (pointed + SIDE_NEIGHBORS + 1).min(items.len());
            let mut indices: Vec<_> = (first..end).collect();
            indices.sort_by_key(|i| i.abs_diff(pointed));
            for i in indices {
                let big = match style {
                    Style::Fan => false,
                    Style::Deck => i + 1 >= pointed && i <= pointed + 4,
                    _ => i.abs_diff(pointed) <= BIG_NEIGHBORS,
                };
                if big { wanted.push((items[i].clone(), "big")); }
                if style != Style::Deck { wanted.push((items[i].clone(), "side")); }
            }
        }
        Self(wanted)
    }

    fn keeps(&self, path: &str, kind: &str) -> bool {
        self.0.iter().any(|(p, k)| *k == kind && p == path)
    }
}

struct Job {
    path: String,
    kinds: Vec<&'static str>,
}

/// Where the grid's panel, its pictures and their cells are on a screen.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Grid {
    panel: (f64, f64, f64, f64),
    cols: usize,
    cell: (f64, f64),
}

impl Grid {
    /// On a screen `sw` by `sh`, whose shape the cells have: a picture is cut there as it will be.
    fn new(sw: f64, sh: f64) -> Self {
        let (w, h) = ((sw - 80.0).min(PANEL.0).round(), (sh - 140.0).min(PANEL.1).round());
        let inside = w - 2.0 * INSET;
        let cols = ((inside + GRID_GAP) / (CELL + GRID_GAP)).floor().clamp(2.0, 6.0) as usize;
        let cw = ((inside - (cols - 1) as f64 * GRID_GAP) / cols as f64).floor();
        let shape = (sh / sw).clamp(0.4, 0.75);
        Self { panel: (((sw - w) / 2.0).round(), ((sh - h) / 2.0).round(), w, h), cols, cell: (cw, (cw * shape).round()) }
    }

    /// The part of the panel the pictures scroll in: its top and its height.
    fn view(&self) -> (f64, f64) {
        (self.panel.1 + HEAD, self.panel.3 - HEAD)
    }

    fn step(&self) -> f64 {
        self.cell.1 + GRID_GAP
    }

    /// Where picture `i` is, unscrolled.
    fn at(&self, i: usize) -> (f64, f64) {
        let (row, col) = ((i / self.cols) as f64, (i % self.cols) as f64);
        (self.panel.0 + INSET + col * (self.cell.0 + GRID_GAP), self.view().0 + row * self.step())
    }

    /// How far `n` pictures scroll.
    fn reach(&self, n: usize) -> f64 {
        (n.div_ceil(self.cols) as f64 * self.step() - GRID_GAP + INSET - self.view().1).max(0.0)
    }

    /// The pictures in view with `scroll`, and `more` rows before and after them.
    fn seen(&self, n: usize, scroll: f64, more: usize) -> std::ops::Range<usize> {
        let first = ((scroll / self.step()).floor().max(0.0) as usize).saturating_sub(more);
        let last = ((scroll + self.view().1) / self.step()).ceil() as usize + more;
        (first * self.cols).min(n)..(last * self.cols).min(n)
    }

    /// `scroll`, moved as little as it takes to have all of picture `i` in view.
    fn showing(&self, i: usize, n: usize, scroll: f64) -> f64 {
        let top = (i / self.cols) as f64 * self.step();
        let low = top + self.cell.1 + INSET - self.view().1;
        scroll.min(top).max(low).clamp(0.0, self.reach(n))
    }
}

/// The picker's style, and how its pictures are cut for it and for Roundness.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Cut {
    style: Style,
    round: f64,
}

impl Cut {
    fn read(table: &toml::Table) -> Self {
        Self {
            style: Style::read(table),
            round: kit::style::roundness(kit::prefs::number(table, "ui_round", 1.0)),
        }
    }

    fn slanted(self) -> bool {
        self.style == Style::Slanted
    }

    /// How far sideways a side leans for each pixel of height.
    fn lean(self) -> f64 {
        if self.slanted() { 21.0_f64.to_radians().tan() } else { 0.0 }
    }

    /// The chosen picture's width in the row: either shape is as wide from end to end.
    fn big(self) -> f64 {
        if self.slanted() { 600.0 } else { 768.0 }
    }

    /// The sizes the chosen picture and the others are cut in.
    fn size(self, kind: &str) -> (f64, f64) {
        match (self.style, kind) {
            (Style::Fan, _) => FAN_CARD,
            (Style::Deck, _) => DECK_CARD,
            (_, "big") => (self.big(), BIG_H),
            _ => (SMALL_W, SMALL_H),
        }
    }

    fn radius(self) -> f64 {
        self.round * match self.style {
            Style::Slanted => 14.0,
            Style::Fan => 24.0,
            _ => 28.0,
        }
    }

    /// How much wider than the picture its texture is on every side, for the shadow in it: drawing
    /// one on its own for every card costs as much as the cards.
    fn rim(self) -> f64 {
        if matches!(self.style, Style::Fan | Style::Deck) { SHADE } else { 0.0 }
    }

    /// How near the corner its curve is pulled: all the way, or as far as makes a circle's.
    fn pull(self) -> f64 {
        if self.slanted() { 1.0 } else { 0.5523 }
    }

    /// For the stash: empty is how its pictures were always cut.
    fn tag(self) -> String {
        let shape = match self.style {
            Style::Slanted => "",
            Style::Fan => "-fan-shaded",
            Style::Deck => "-deck-shaded",
            _ => "-straight",
        };
        if self.round == 1.0 { shape.into() } else { format!("{shape}-r{:.2}", self.round) }
    }
}

const HUES: [(&str, &str); 8] = [("Red", "#ff3b30"), ("Orange", "#ff9500"), ("Yellow", "#ffd60a"), ("Green", "#30d158"), ("Blue", "#0a84ff"), ("Purple", "#a23fe0"), ("Pink", "#ff5fa2"), ("Gray", "#a1a1a8")];

#[derive(Clone, Copy, PartialEq)]
enum Hit {
    Card(usize),
    Shuffle,
    Hue(usize),
    Search,
    /// The bar or the grid's panel, beside anything to press.
    Bar,
}

struct State {
    app: Rc<App>,
    window: gtk::Window,
    canvas: Canvas,
    open: bool,
    scrim: Option<gtk::Window>,
    size: (f64, f64),
    listing: u64,
    all: Rc<Vec<String>>,
    items: Rc<Vec<String>>,
    pointed: usize,
    original: String,
    /// The mode the picture is chosen for, when Settings opened the picker for one: picking then
    /// sets that mode's wallpaper instead of the desktop's.
    mode: Option<String>,
    thumbs: HashMap<String, gdk::Texture>,
    pending: Vec<String>,
    queue: Vec<Job>,
    busy: usize,
    born: HashMap<String, i64>,
    big: HashMap<String, gdk::Texture>,
    side: HashMap<String, gdk::Texture>,
    ring: Option<gdk::Texture>,
    ghosts: Option<(gdk::Texture, gdk::Texture)>,
    wanted: Previews,
    output: String,
    colors: Rc<HashMap<String, u8>>,
    hue: Option<usize>,
    query: String,
    cut: Cut,
    fade: Tween,
    focus: Tween,
    rise: Tween,
    scroll: Tween,
    /// Where the ring around the chosen picture is in the grid, unscrolled.
    ring_at: (Tween, Tween),
    /// How far out the search is: it only shows while something is typed.
    search: Tween,
    /// The turn of the wheel that hasn't made a whole step yet.
    turned: f64,
    preview_wait: u64,
    hits: Vec<(Hit, graphene::Rect)>,
    /// The fan's cards as they were drawn: which, its turn in degrees and how far it is out.
    fan: Vec<(usize, f64, f64)>,
    feel: Rc<Feel<Hit>>,
    hover: Option<Hit>,
    region: bool,
    ticking: bool,
}

#[derive(Clone)]
pub struct Picker(Rc<RefCell<State>>);

pub fn toggle(app: &Rc<App>) {
    let existing = app.picker.borrow().clone();
    let picker = existing.unwrap_or_else(|| {
        let p = Picker::new(app);
        *app.picker.borrow_mut() = Some(p.clone());
        p
    });
    picker.toggle();
}

/// Opens the picker to choose the wallpaper of the mode `name`.
pub fn choose_for_mode(app: &Rc<App>, name: &str) {
    let existing = app.picker.borrow().clone();
    let picker = existing.unwrap_or_else(|| {
        let p = Picker::new(app);
        *app.picker.borrow_mut() = Some(p.clone());
        p
    });
    if picker.0.borrow().open { picker.close(false); }
    picker.open_for(Some(name.to_string()));
}

/// What the picker starts on: the mode's own picture when it has one, else the screen's.
fn original(app: &App, output: &str, mode: Option<&str>) -> String {
    let own = mode.and_then(|name| {
        let modes = kit::modes::Modes::read(&kit::prefs::read()).ok()?;
        modes.profiles.into_iter().find(|m| m.name == name)?.wallpaper
    });
    own.unwrap_or_else(|| app.wallpapers.chosen(output))
}

thread_local! {
    static SLIDE_EVERY: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
    static SLIDES: RefCell<Option<glib::SourceId>> = const { RefCell::new(None) };
    static WALL_DIR: RefCell<(String, bool, bool)> = RefCell::new(source_settings(&crate::config::table()));
}

/// What decides which pictures are listed.
fn source_settings(table: &toml::Table) -> (String, bool, bool) {
    (kit::prefs::text(table, "wall_dir", ""), kit::prefs::flag(table, "show_digit_wallpaper", true), subfolders(table))
}

fn subfolders(table: &toml::Table) -> bool {
    let (key, default) = kit::prefs::WALL_SUBFOLDERS;
    kit::prefs::flag(table, key, default)
}

/// The settings changed (called by the shell's watch on them): reload the selected source in
/// place, keeping the current preview and search.
pub fn prefs_changed(app: &Rc<App>) {
    if app.wallpapers.prefs_changed() { crate::retheme(app); }
    let picker = app.picker.borrow().clone();
    let table = crate::config::table();
    if let Some(picker) = picker {
        picker.reshape(Cut::read(&table));
        picker.refresh_layout();
    }
    let dir = source_settings(&table);
    let changed = WALL_DIR.with(|old| old.replace(dir.clone()) != dir);
    if changed {
        let picker = app.picker.borrow().clone();
        if let Some(picker) = picker {
            let open = picker.0.borrow().open;
            if open {
                picker.0.borrow_mut().preview_wait += 1;
                picker.load();
            }
        }
    }
    let every = kit::prefs::number(&table, "wallpaper_every", 0.0).to_bits();
    if SLIDE_EVERY.with(|old| old.get() != every) { slideshow(app); }
    crate::menubar::prefs_changed(app);
}

pub fn slideshow(app: &Rc<App>) {
    // Initialize the folder before the first config change, even if the picker stays closed.
    WALL_DIR.with(|_| {});
    if let Some(id) = SLIDES.with(|s| s.borrow_mut().take()) {
        id.remove();
    }
    let every = kit::prefs::number(&crate::config::table(), "wallpaper_every", 0.0);
    SLIDE_EVERY.with(|old| old.set(every.to_bits()));
    if !every.is_finite() || every < 1.0 {
        return;
    }
    let weak = Rc::downgrade(app);
    let id = glib::timeout_add_local(Duration::from_secs((every * 60.0) as u64), move || {
        let Some(app) = weak.upgrade() else { return glib::ControlFlow::Break };
        glib::spawn_future_local(async move {
            let images = gio::spawn_blocking(|| unique_images(Vec::new())).await.unwrap_or_default();
            if !images.is_empty() && (images.len() > 1 || app.wallpapers.layout() == wallpaper::Layout::Separate) && app.wallpapers.rotate(&images) { crate::retheme(&app); }
        });
        glib::ControlFlow::Continue
    });
    SLIDES.with(|s| *s.borrow_mut() = Some(id));
}

fn list() -> Vec<String> {
    yours(wallpaper::used(), wallpaper::bundled(), unique_images(Vec::new()))
}

/// The wallpapers: those in the folder for them, the ones set last first. A picture set from
/// anywhere else isn't one of them, and is only there while it's the wallpaper.
fn yours(used: Vec<String>, bundled: Option<String>, folder: Vec<String>) -> Vec<String> {
    let own: HashSet<&String> = folder.iter().chain(&bundled).collect();
    let first: Vec<String> = used.into_iter().filter(|p| own.contains(p)).collect();
    unique_paths(first.into_iter().chain(bundled.clone()).chain(folder.iter().cloned()))
}

fn include_current(images: &mut Vec<String>, current: &str, hidden: Option<&str>) {
    if !current.is_empty() && !images.iter().any(|p| p == current) {
        images.insert(0, current.to_owned());
    }
    if let Some(path) = hidden { images.retain(|p| p != path); }
}

fn unique_paths(paths: impl IntoIterator<Item = String>) -> Vec<String> {
    let mut seen = HashSet::new();
    paths.into_iter().filter(|p| seen.insert(p.clone())).collect()
}

fn unique_images(mut out: Vec<String>) -> Vec<String> {
    let deep = subfolders(&crate::config::table());
    for dir in wallpaper::directories() { out.extend(if deep { wallpaper::listed_deep(&dir) } else { wallpaper::listed(&dir) }); }
    unique_paths(out)
}

fn colors_file() -> std::path::PathBuf {
    kit::theme::state_dir().join("wallpaper-colors")
}

fn load_colors() -> HashMap<String, u8> {
    std::fs::read_to_string(colors_file())
        .unwrap_or_default()
        .lines()
        .filter_map(|l| {
            let mut p = l.splitn(3, '\t');
            let stamp = p.next()?;
            let bucket: u8 = p.next()?.parse().ok()?;
            let path = p.next()?;
            let now = std::fs::metadata(path).ok()?.modified().ok()?.duration_since(std::time::UNIX_EPOCH).ok()?.as_secs().to_string();
            (now == stamp).then(|| (path.to_string(), bucket))
        })
        .collect()
}

fn save_colors(colors: &HashMap<String, u8>) {
    let body: String = colors
        .iter()
        .filter_map(|(p, b)| {
            let stamp = std::fs::metadata(p).ok()?.modified().ok()?.duration_since(std::time::UNIX_EPOCH).ok()?.as_secs();
            Some(format!("{stamp}\t{b}\t{p}\n"))
        })
        .collect();
    let path = colors_file();
    let _ = kit::atomic::write(&path, body);
}

fn classify(path: &str) -> Option<u8> {
    let pb = gdk::gdk_pixbuf::Pixbuf::from_file_at_scale(path, 64, 64, true).ok()?;
    let (w, h, n, rs) = (pb.width() as usize, pb.height() as usize, pb.n_channels() as usize, pb.rowstride() as usize);
    let bytes = pb.read_pixel_bytes();
    let (mut x, mut y, mut weight, mut sats, mut count) = (0.0f64, 0.0f64, 0.0f64, 0.0f64, 0.0f64);
    for py in 0..h {
        for px in 0..w {
            let i = py * rs + px * n;
            let (r, g, b) = (bytes[i] as f64 / 255.0, bytes[i + 1] as f64 / 255.0, bytes[i + 2] as f64 / 255.0);
            let (max, min) = (r.max(g).max(b), r.min(g).min(b));
            let d = max - min;
            let s = if max > 0.0 { d / max } else { 0.0 };
            sats += s;
            count += 1.0;
            if s < 0.22 || max < 0.12 || d < 1e-6 {
                continue;
            }
            let hue = if max == r { ((g - b) / d).rem_euclid(6.0) } else if max == g { (b - r) / d + 2.0 } else { (r - g) / d + 4.0 } * 60.0;
            let wgt = s * max;
            x += hue.to_radians().cos() * wgt;
            y += hue.to_radians().sin() * wgt;
            weight += wgt;
        }
    }
    if count == 0.0 || sats / count < 0.16 || weight / count < 0.06 {
        return Some(7);
    }
    let hue = y.atan2(x).to_degrees().rem_euclid(360.0);
    Some(match hue {
        h if !(15.0..345.0).contains(&h) => 0,
        h if h < 40.0 => 1,
        h if h < 70.0 => 2,
        h if h < 170.0 => 3,
        h if h < 255.0 => 4,
        h if h < 290.0 => 5,
        _ => 6,
    })
}

fn width_at(t: f64, cut: Cut) -> f64 {
    if t < 1.0 {
        let k = (1.0 - t) * (1.0 - t) * (3.0 - 2.0 * (1.0 - t));
        SMALL_W + (cut.big() - SMALL_W) * k
    } else {
        SMALL_W * (1.0 - 0.06 * (t - 1.0)).max(0.62)
    }
}

fn height_at(t: f64) -> f64 {
    if t < 1.0 { BIG_H + (SMALL_H - BIG_H) * t * t * (3.0 - 2.0 * t) } else { (SMALL_H - 26.0 * (t - 1.0)).max(250.0) }
}

/// How far from the middle the picture `d` places from the chosen one is. Slanted ones reach under
/// the chosen one; rectangles are side by side, [`GAP`] apart, while the row moves too.
fn offset(d: f64, cut: Cut) -> f64 {
    let a = d.abs();
    if !cut.slanted() {
        let t = a.min(1.0);
        let pushed = (cut.big() - SMALL_W) / 2.0 * t * t * (3.0 - 2.0 * t);
        // The small ones' widths on the way, which shrink by 6% a place down to 62%.
        let past = (a - 1.0).max(0.0);
        let shrinking = past.min(0.38 / 0.06);
        let small = SMALL_W * (t + shrinking - 0.03 * shrinking * shrinking + 0.62 * (past - shrinking));
        return (pushed + small + GAP * a).copysign(d);
    }
    let steps = (a * 24.0).ceil().max(1.0) as usize;
    let dt = a / steps as f64;
    let mut sum = 0.0;
    for k in 0..steps {
        let t = (k as f64 + 0.5) * dt;
        sum += (width_at(t, cut) + width_at(t + 1.0, cut)) / 2.0 * dt;
    }
    let base = sum + GAP * a;
    if d < 0.0 { -base } else { base }
}

fn shape(cr: &cairo::Context, bw: f64, bh: f64, slant: f64, r: f64, pull: f64) {
    let pts = [(slant, 0.0), (bw, 0.0), (bw - slant, bh), (0.0, bh)];
    let n = pts.len();
    for i in 0..n {
        let p = pts[i];
        let a = pts[(i + n - 1) % n];
        let b = pts[(i + 1) % n];
        let towards = |q: (f64, f64)| {
            let (dx, dy) = (q.0 - p.0, q.1 - p.1);
            let len = (dx * dx + dy * dy).sqrt().max(1e-6);
            let rr = r.min(len / 2.0);
            (p.0 + dx / len * rr, p.1 + dy / len * rr)
        };
        let (s0, s1) = (towards(a), towards(b));
        if i == 0 {
            cr.move_to(s0.0, s0.1);
        } else {
            cr.line_to(s0.0, s0.1);
        }
        let near = |q: (f64, f64)| (q.0 + (p.0 - q.0) * pull, q.1 + (p.1 - q.1) * pull);
        let (c0, c1) = (near(s0), near(s1));
        cr.curve_to(c0.0, c0.1, c1.0, c1.1, s1.0, s1.1);
    }
    cr.close_path();
}

fn card_box(kind: &str, sf: f64, cut: Cut) -> (i32, i32, f64) {
    let k = cut.lean();
    let (w, h) = if kind == "grid" { (GRID_W, GRID_H) } else { cut.size(kind) };
    let reach = if kind == "grid" { w } else { w + h * k };
    ((reach * sf).round() as i32, (h * sf).round() as i32, h * k * sf)
}

fn card_tag(kind: &str, sf: f64, cut: Cut) -> String {
    // The size is in the grid's: its pictures were smaller once.
    if kind == "grid" { format!("{kind}{GRID_W}@{sf}") } else { format!("{kind}{}@{sf}", cut.tag()) }
}

fn build(master: &gdk::gdk_pixbuf::Pixbuf, kind: &str, sf: f64, cut: Cut) -> Option<gdk::Texture> {
    let (bw, bh, slant) = card_box(kind, sf, cut);
    let pb = crate::stash::cover(master, bw, bh)?;
    if kind == "grid" {
        return Some(crate::stash::texture(&pb));
    }
    let img = surface_of(&pb)?;
    let rim = (cut.rim() * sf).round();
    let out = cairo::ImageSurface::create(cairo::Format::ARgb32, bw + 2 * rim as i32, bh + 2 * rim as i32).ok()?;
    {
        let cr = cairo::Context::new(&out).ok()?;
        cr.translate(rim, rim);
        styles::shade(&cr, (bw as f64, bh as f64), rim, cut.radius() * sf);
        shape(&cr, bw as f64, bh as f64, slant, cut.radius() * sf, cut.pull());
        cr.clip();
        cr.set_source_surface(&img, 0.0, 0.0).ok()?;
        cr.paint().ok()?;
    }
    let (bytes, pw, ph, stride) = finish(out)?;
    Some(gdk::MemoryTexture::new(pw, ph, gdk::MemoryFormat::B8g8r8a8Premultiplied, &glib::Bytes::from_owned(bytes), stride).upcast())
}

fn cards(path: &str, want: &[&'static str], sf: f64, cut: Cut, accent: Option<Rgb>) -> Vec<(&'static str, gdk::Texture)> {
    if let Some(color) = accent && let Some(pb) = wallpaper::still(color, ((768.0 * sf) as i32, (BIG_H * sf) as i32)) {
        return want.iter().filter_map(|&kind| Some((kind, build(&pb, kind, sf, cut)?))).collect();
    }
    let mut out = Vec::new();
    let mut make = Vec::new();
    for &kind in want {
        if let Some(t) = crate::stash::get(path, &card_tag(kind, sf, cut)) {
            out.push((kind, t));
        } else {
            make.push(kind);
        }
    }
    if make.is_empty() { return out; }
    let need: Vec<(i32, i32)> = make.iter().map(|k| { let (w, h, _) = card_box(k, sf, cut); (w, h) }).collect();
    let Some(master) = crate::stash::master(path, &need) else { return out };
    for kind in make {
        if let Some(t) = build(&master, kind, sf, cut) {
            crate::stash::put(path, &card_tag(kind, sf, cut), t.clone());
            out.push((kind, t));
        }
    }
    drop(master);
    kit::app::trim();
    out
}

fn surface_of(pb: &gdk::gdk_pixbuf::Pixbuf) -> Option<cairo::ImageSurface> {
    let (w, h, n, rs) = (pb.width(), pb.height(), pb.n_channels() as usize, pb.rowstride() as usize);
    let bytes = pb.read_pixel_bytes();
    let mut img = cairo::ImageSurface::create(cairo::Format::Rgb24, w, h).ok()?;
    let stride = img.stride() as usize;
    {
        let mut data = img.data().ok()?;
        for y in 0..h as usize {
            for x in 0..w as usize {
                let i = y * rs + x * n;
                let o = y * stride + x * 4;
                data[o] = bytes[i + 2];
                data[o + 1] = bytes[i + 1];
                data[o + 2] = bytes[i];
                data[o + 3] = 255;
            }
        }
    }
    Some(img)
}

fn finish(mut out: cairo::ImageSurface) -> Option<(Vec<u8>, i32, i32, usize)> {
    out.flush();
    let (w, h, stride) = (out.width(), out.height(), out.stride() as usize);
    let data = out.data().ok()?.to_vec();
    Some((data, w, h, stride))
}

fn outline(w: f64, h: f64, sf: f64, cut: Cut, solid: bool) -> Option<gdk::Texture> {
    let k = cut.lean();
    let (bw, bh) = (((w + h * k) * sf).round() as i32, (h * sf).round() as i32);
    let out = cairo::ImageSurface::create(cairo::Format::ARgb32, bw, bh).ok()?;
    {
        let cr = cairo::Context::new(&out).ok()?;
        if solid {
            shape(&cr, bw as f64, bh as f64, h * k * sf, cut.radius() * sf, cut.pull());
            cr.set_source_rgba(1.0, 1.0, 1.0, 1.0);
            cr.fill().ok()?;
        } else {
            let lw = 2.0 * sf;
            cr.translate(lw / 2.0, lw / 2.0);
            shape(&cr, bw as f64 - lw, bh as f64 - lw, (h * k * sf) - lw / 2.0, cut.radius() * sf - lw / 2.0, cut.pull());
            cr.set_source_rgba(1.0, 1.0, 1.0, 0.9);
            cr.set_line_width(lw);
            cr.stroke().ok()?;
        }
    }
    let (bytes, pw, ph, stride) = finish(out)?;
    Some(gdk::MemoryTexture::new(pw, ph, gdk::MemoryFormat::B8g8r8a8Premultiplied, &glib::Bytes::from_owned(bytes), stride).upcast())
}

fn rounded(x: f64, y: f64, w: f64, h: f64, r: f64) -> gsk::RoundedRect {
    gsk::RoundedRect::from_rect(graphene::Rect::new(x as f32, y as f32, w as f32, h as f32), r as f32)
}

impl Picker {
    fn new(app: &Rc<App>) -> Self {
        let window = gtk::Window::new();
        window.init_layer_shell();
        window.set_layer(Layer::Overlay);
        window.set_namespace(Some("digit-wallpapers"));
        for e in [Edge::Left, Edge::Right, Edge::Top, Edge::Bottom] {
            window.set_anchor(e, true);
        }
        window.set_exclusive_zone(-1);
        window.set_keyboard_mode(KeyboardMode::None);
        window.add_css_class("digit");
        let canvas: Canvas = glib::Object::new();
        window.set_child(Some(&canvas));
        let state = Rc::new(RefCell::new(State {
            app: app.clone(),
            window,
            canvas: canvas.clone(),
            open: false,
            scrim: None,
            size: (1920.0, 1080.0),
            listing: 0,
            all: Rc::default(),
            items: Rc::default(),
            pointed: 0,
            original: String::new(),
            mode: None,
            thumbs: HashMap::new(),
            pending: Vec::new(),
            queue: Vec::new(),
            busy: 0,
            born: HashMap::new(),
            big: HashMap::new(),
            side: HashMap::new(),
            ring: None,
            ghosts: None,
            wanted: Previews::default(),
            output: String::new(),
            colors: Rc::default(),
            hue: None,
            query: String::new(),
            cut: Cut::read(&crate::config::table()),
            fade: Tween::still(0.0),
            focus: Tween::still(0.0),
            rise: Tween::still(0.0),
            scroll: Tween::still(0.0),
            ring_at: (Tween::still(0.0), Tween::still(0.0)),
            search: Tween::still(0.0),
            turned: 0.0,
            preview_wait: 0,
            hits: Vec::new(),
            fan: Vec::new(),
            feel: Rc::default(),
            hover: None,
            region: false,
            ticking: false,
        }));
        *canvas.imp().state.borrow_mut() = Rc::downgrade(&state);
        let picker = Picker(state);
        picker.wire();
        picker
    }

    fn wire(&self) {
        let (window, canvas) = {
            let s = self.0.borrow();
            (s.window.clone(), s.canvas.clone())
        };
        let keys = gtk::EventControllerKey::new();
        let weak = Rc::downgrade(&self.0);
        keys.connect_key_pressed(move |_, key, _, mods| {
            let Some(s) = weak.upgrade() else { return glib::Propagation::Proceed };
            let me = Picker(s);
            let shift = mods.contains(gdk::ModifierType::SHIFT_MASK);
            let grid = me.0.borrow().grid();
            let cols = me.columns() as i32;
            match key {
                gdk::Key::Escape => {
                    let searching = !me.0.borrow().query.is_empty();
                    if searching {
                        me.0.borrow_mut().query.clear();
                        me.refilter();
                    } else {
                        me.close(false);
                    }
                }
                gdk::Key::Return | gdk::Key::KP_Enter => me.close(true),
                gdk::Key::Right => me.point_by(1),
                gdk::Key::Left => me.point_by(-1),
                gdk::Key::Down if grid => me.point_by(cols),
                gdk::Key::Up if grid => me.point_by(-cols),
                gdk::Key::Home => me.point_by(-100_000),
                gdk::Key::End => me.point_by(100_000),
                gdk::Key::Tab if !shift => me.point_by(1),
                gdk::Key::ISO_Left_Tab | gdk::Key::Tab => me.point_by(-1),
                gdk::Key::BackSpace => {
                    let changed = me.0.borrow_mut().query.pop().is_some();
                    if changed {
                        me.refilter();
                    }
                }
                _ => {
                    let Some(c) = key.to_unicode().filter(|c| !c.is_control() && (c.is_alphanumeric() || " -_.".contains(*c))) else { return glib::Propagation::Proceed };
                    if mods.intersects(gdk::ModifierType::CONTROL_MASK | gdk::ModifierType::ALT_MASK) {
                        return glib::Propagation::Proceed;
                    }
                    if c == ' ' && me.0.borrow().query.is_empty() {
                        me.close(true);
                        return glib::Propagation::Stop;
                    }
                    me.0.borrow_mut().query.extend(c.to_lowercase());
                    me.refilter();
                }
            }
            glib::Propagation::Stop
        });
        window.add_controller(keys);
        let motion = gtk::EventControllerMotion::new();
        let weak = Rc::downgrade(&self.0);
        motion.connect_motion(move |_, x, y| {
            if let Some(s) = weak.upgrade() {
                let me = Picker(s);
                let hit = me.hit(x, y);
                me.hover(hit);
            }
        });
        let weak = Rc::downgrade(&self.0);
        motion.connect_leave(move |_| {
            if let Some(s) = weak.upgrade() {
                Picker(s).hover(None);
            }
        });
        canvas.add_controller(motion);
        let click = gtk::GestureClick::new();
        let weak = Rc::downgrade(&self.0);
        click.connect_pressed(move |_, _, x, y| {
            if let Some(s) = weak.upgrade() {
                let me = Picker(s);
                if let Some(hit) = me.hit(x, y) {
                    me.0.borrow().feel.press(hit, glib::monotonic_time());
                }
                me.kick();
            }
        });
        let weak = Rc::downgrade(&self.0);
        click.connect_end(move |_, _| {
            if let Some(s) = weak.upgrade() {
                s.borrow().feel.release(glib::monotonic_time());
                Picker(s).kick();
            }
        });
        let weak = Rc::downgrade(&self.0);
        click.connect_released(move |_, n, x, y| {
            let Some(s) = weak.upgrade() else { return };
            let me = Picker(s);
            match me.hit(x, y) {
                // In the grid a click is the choice, and the grid stays for another.
                Some(Hit::Card(i)) if me.0.borrow().grid() && me.0.borrow().mode.is_none() => me.choose(i),
                Some(Hit::Card(i)) => {
                    let pointed = me.0.borrow().pointed;
                    if n >= 2 || pointed == i {
                        me.point(i, true);
                        me.close(true);
                    } else {
                        me.point(i, true);
                    }
                }
                Some(Hit::Shuffle) => {
                    let n = me.0.borrow().items.len();
                    if n > 1 {
                        let at = me.0.borrow().pointed;
                        let mut pick = (glib::random_int_range(0, n as i32)) as usize;
                        if pick == at {
                            pick = (pick + 1) % n;
                        }
                        me.point(pick, true);
                    }
                }
                Some(Hit::Hue(h)) => {
                    {
                        let mut s = me.0.borrow_mut();
                        s.hue = if s.hue == Some(h) { None } else { Some(h) };
                    }
                    me.refilter();
                }
                Some(Hit::Search) => {
                    let had = !std::mem::take(&mut me.0.borrow_mut().query).is_empty();
                    if had { me.refilter(); }
                }
                Some(Hit::Bar) => {}
                None => me.close(false),
            }
        });
        canvas.add_controller(click);
        let wheel = gtk::EventControllerScroll::new(gtk::EventControllerScrollFlags::BOTH_AXES);
        let weak = Rc::downgrade(&self.0);
        wheel.connect_scroll(move |wheel, dx, dy| {
            if let Some(s) = weak.upgrade() {
                let me = Picker(s);
                let d = if dx.abs() > dy.abs() { dx } else { dy };
                // A wheel tells clicks, a touchpad pixels.
                let clicks = wheel.unit() == gdk::ScrollUnit::Wheel;
                if me.0.borrow().grid() {
                    me.scroll_by(if clicks { d * 120.0 } else { d });
                } else {
                    let steps = {
                        let mut s = me.0.borrow_mut();
                        s.turned += if clicks { d } else { d / 60.0 };
                        let whole = s.turned.trunc();
                        s.turned -= whole;
                        whole as i32
                    };
                    if steps != 0 { me.point_by(steps); }
                }
            }
            glib::Propagation::Stop
        });
        canvas.add_controller(wheel);
    }

    fn columns(&self) -> usize {
        self.0.borrow().layout().cols
    }

    fn scroll_by(&self, by: f64) {
        {
            let mut s = self.0.borrow_mut();
            let to = (s.scroll.target() + by).clamp(0.0, s.layout().reach(s.items.len()));
            if motion::reduced() { s.scroll.set(to) } else { s.scroll.go(to, glib::monotonic_time(), 220, motion::STANDARD) }
        }
        self.request_thumbs();
        self.kick();
    }

    /// Sets picture `i` as the wallpaper and leaves the grid open.
    fn choose(&self, i: usize) {
        self.point(i, true);
        let (app, path, output) = {
            let mut s = self.0.borrow_mut();
            // No preview of it on top of that.
            s.preview_wait += 1;
            let Some(path) = s.items.get(i).cloned() else { return };
            (s.app.clone(), path, s.output.clone())
        };
        if app.wallpapers.commit(path.clone(), &output) {
            self.0.borrow_mut().original = path;
            crate::retheme(&app);
        }
        self.kick();
    }

    fn toggle(&self) {
        let open = self.0.borrow().open;
        if open { self.close(false) } else { self.open_for(None) }
    }

    fn open_for(&self, mode: Option<String>) {
        let output = compositor::focused_output();
        let monitor = crate::screens::for_output(output.as_deref());
        let (window, app) = { let s = self.0.borrow(); (s.window.clone(), s.app.clone()) };
        let size = monitor.as_ref().map(|m| (m.geometry().width() as f64, m.geometry().height() as f64)).unwrap_or((1920.0, 1080.0));
        let output = monitor.as_ref().and_then(|m| m.connector()).map(|c| c.to_string()).unwrap_or_default();
        let original = original(&app, &output, mode.as_deref());
        if window.monitor() != monitor { window.set_visible(false); }
        window.set_monitor(monitor.as_ref());
        {
            let mut s = self.0.borrow_mut();
            s.size = size;
            s.output = output;
            s.original = original;
            s.mode = mode;
            s.open = true;
            s.region = false;
            s.items = Rc::default();
            s.query.clear();
            s.search.set(0.0);
            s.hue = None;
            if s.colors.is_empty() { s.colors = Rc::new(load_colors()); }
            let now = glib::monotonic_time();
            s.fade.go(1.0, now, 220, motion::STANDARD);
            s.rise.set(0.0);
            s.rise.go(1.0, now, 520, motion::EMPHASIZED_DECEL);
        }
        window.set_keyboard_mode(KeyboardMode::Exclusive);
        if self.0.borrow().scrim.is_none() {
            let weak = Rc::downgrade(&self.0);
            let scrim = crate::paint::scrim(monitor.as_ref(), move || {
                if let Some(s) = weak.upgrade() { Picker(s).close(false); }
            });
            self.0.borrow_mut().scrim = Some(scrim);
        }
        window.present();
        self.refresh_layout();
        self.load();
        self.kick();
        glib::spawn_future_local(async { let _ = gio::spawn_blocking(crate::stash::prune).await; });
    }

    /// The row's pictures in another shape from now on.
    fn reshape(&self, cut: Cut) {
        {
            let mut s = self.0.borrow_mut();
            if s.cut == cut { return; }
            s.cut = cut;
            s.big.clear();
            s.side.clear();
            s.ring = None;
            s.ghosts = None;
            if !s.open { return; }
        }
        self.refocus();
    }

    /// The screens or the wallpaper choices changed: keep choosing for a screen that is there.
    pub(crate) fn refresh_layout(&self) {
        if !self.0.borrow().open { return; }
        let (app, output, mode) = { let s = self.0.borrow(); (s.app.clone(), s.output.clone(), s.mode.clone()) };
        let monitors = app.wallpapers.monitors();
        let output = if monitors.iter().any(|m| m.output == output) { output } else { monitors.first().map(|m| m.output.clone()).unwrap_or_default() };
        let original = original(&app, &output, mode.as_deref());
        let moved = {
            let mut s = self.0.borrow_mut();
            let moved = s.output != output || s.original != original;
            s.output = output;
            s.original = original;
            if moved {
                s.pointed = s.items.iter().position(|p| *p == s.original).unwrap_or(0);
                let pointed = s.pointed as f64;
                s.focus.set(pointed);
                s.show_pointed(None);
                s.preview_wait += 1;
                let now = glib::monotonic_time();
                s.rise.set(0.0);
                s.rise.go(1.0, now, 240, motion::STANDARD);
            }
            moved
        };
        if moved { self.request_thumbs(); }
        self.kick();
    }

    fn close(&self, keep: bool) {
        let (app, chosen, window, scrim) = {
            let mut s = self.0.borrow_mut();
            if !s.open {
                return;
            }
            s.open = false;
            s.preview_wait += 1;
            let now = glib::monotonic_time();
            s.fade.go(0.0, now, 180, motion::FAST_EFFECTS);
            s.rise.go(0.0, now, 220, motion::Curve::new(0.3, 0.0, 0.8, 0.15));
            s.queue.clear();
            (s.app.clone(), s.items.get(s.pointed).cloned(), s.window.clone(), s.scrim.take())
        };
        let mode = self.0.borrow_mut().mode.take();
        window.set_keyboard_mode(KeyboardMode::None);
        if let Some(scrim) = scrim { scrim.destroy(); }
        let output = self.0.borrow().output.clone();
        match (keep, chosen, mode) {
            (true, Some(path), Some(name)) => {
                // The shell hears the change and shows it if the mode is on.
                app.wallpapers.unpreview(&output);
                crate::wallpaper::history(&path);
                if let Err(e) = kit::modes::update(&name, |m| m.wallpaper = Some(path)) {
                    eprintln!("digit: {e}");
                }
            }
            (true, Some(path), None) => {
                if app.wallpapers.commit(path, &output) {
                    crate::retheme(&app);
                } else {
                    app.wallpapers.unpreview(&output);
                }
            }
            _ => app.wallpapers.unpreview(&output),
        }
        self.kick();
        // Once it has faded out, let go of every picture it made; opening again fetches what
        // it shows from the stash on disk, and the memory goes back to the system.
        let weak = Rc::downgrade(&self.0);
        glib::timeout_add_local_once(std::time::Duration::from_millis(900), move || {
            let Some(state) = weak.upgrade() else { return };
            let Ok(mut s) = state.try_borrow_mut() else { return };
            if s.open {
                return;
            }
            s.thumbs = HashMap::new();
            s.big = HashMap::new();
            s.side = HashMap::new();
            s.born = HashMap::new();
            s.wanted = Previews::default();
            s.ring = None;
            s.ghosts = None;
            s.items = Rc::default();
            s.all = Rc::default();
            drop(s);
            kit::app::trim_later(200);
        });
    }

    fn load(&self) {
        let generation = {
            let mut s = self.0.borrow_mut();
            s.listing += 1;
            s.listing
        };
        let weak = Rc::downgrade(&self.0);
        glib::spawn_future_local(async move {
            let all = gio::spawn_blocking(list).await.unwrap_or_default();
            let Some(state) = weak.upgrade() else { return };
            {
                let mut s = state.borrow_mut();
                if s.listing != generation || !s.open { return; }
                let mut all = all;
                let hidden = wallpaper::bundled().filter(|_| !kit::prefs::flag(&crate::config::table(), "show_digit_wallpaper", true));
                include_current(&mut all, &s.original, hidden.as_deref());
                s.all = Rc::new(all);
            }
            Picker(state).refilter();
        });
        let weak = Rc::downgrade(&self.0);
        glib::timeout_add_local_once(Duration::from_millis(1600), move || {
            if let Some(state) = weak.upgrade() {
                let me = Picker(state);
                if me.0.borrow().open {
                    me.classify_missing();
                }
            }
        });
    }

    fn refilter(&self) {
        {
            let mut s = self.0.borrow_mut();
            let out = if s.query.is_empty() { 0.0 } else { 1.0 };
            if s.search.target() != out {
                if motion::reduced() { s.search.set(out) } else { s.search.go(out, glib::monotonic_time(), 240, motion::EMPHASIZED_DECEL) }
            }
            let current = s.items.get(s.pointed).cloned().unwrap_or_else(|| s.original.clone());
            let q = s.query.clone();
            let hue = s.hue;
            let colors = s.colors.clone();
            s.items = Rc::new(s
                .all
                .iter()
                .filter(|p| q.is_empty() || std::path::Path::new(p).file_stem().is_some_and(|n| n.to_string_lossy().to_lowercase().contains(&q)))
                .filter(|p| hue.is_none_or(|h| colors.get(*p).copied() == Some(h as u8)))
                .cloned()
                .collect());
            s.pointed = s.items.iter().position(|p| *p == current).unwrap_or(0);
            let p = s.pointed as f64;
            s.focus.set(p);
            s.show_pointed(None);
        }
        self.request_thumbs();
        self.kick();
    }

    fn refocus(&self) {
        {
            let mut s = self.0.borrow_mut();
            let p = s.pointed as f64;
            s.focus.set(p);
            s.show_pointed(None);
        }
        self.request_thumbs();
        self.kick();
    }

    fn classify_missing(&self) {
        let todo: Vec<String> = {
            let s = self.0.borrow();
            s.all.iter().filter(|p| !s.colors.contains_key(*p)).take(400).cloned().collect()
        };
        if todo.is_empty() {
            return;
        }
        let weak = Rc::downgrade(&self.0);
        glib::spawn_future_local(async move {
            let found = gio::spawn_blocking(move || todo.into_iter().filter_map(|p| classify(&p).map(|b| (p, b))).collect::<Vec<_>>()).await.unwrap_or_default();
            let Some(state) = weak.upgrade() else { return };
            let colors = {
                let mut s = state.borrow_mut();
                Rc::make_mut(&mut s.colors).extend(found);
                s.colors.clone()
            };
            save_colors(&colors);
            let me = Picker(state);
            if me.0.borrow().hue.is_some() {
                me.refilter();
            } else {
                me.kick();
            }
        });
    }

    fn point_by(&self, by: i32) {
        let (n, at) = {
            let s = self.0.borrow();
            (s.items.len() as i64, s.pointed as i64)
        };
        if n == 0 {
            return;
        }
        self.point((at + by as i64).clamp(0, n - 1) as usize, false);
    }

    fn point(&self, i: usize, now_preview: bool) {
        let generation = {
            let mut s = self.0.borrow_mut();
            if i >= s.items.len() {
                return;
            }
            let now = glib::monotonic_time();
            if s.pointed != i {
                s.pointed = i;
                s.focus.go(i as f64, now, 380, motion::EMPHASIZED_DECEL);
                s.show_pointed(Some(now));
            }
            s.preview_wait += 1;
            s.preview_wait
        };
        self.request_thumbs();
        self.kick();
        let weak = Rc::downgrade(&self.0);
        let delay = if now_preview { 0 } else { 150 };
        glib::timeout_add_local_once(Duration::from_millis(delay), move || {
            let Some(state) = weak.upgrade() else { return };
            let (app, path, output, from) = {
                let s = state.borrow();
                if s.preview_wait != generation || !s.open {
                    return;
                }
                (s.app.clone(), s.items.get(s.pointed).cloned(), s.output.clone(), s.opens_from())
            };
            if let Some(path) = path {
                app.wallpapers.preview(path, &output, from);
            }
        });
    }

    pub(crate) fn accent_changed(&self) {
        let Some(path) = wallpaper::bundled() else { return };
        let mut s = self.0.borrow_mut();
        s.big.remove(&path);
        s.side.remove(&path);
        s.thumbs.remove(&path);
        if !s.open { return; }
        drop(s);
        self.request_thumbs();
    }

    fn request_thumbs(&self) {
        let canvas = self.0.borrow().canvas.clone();
        let sf = canvas.scale_factor().max(1) as f64;
        let grid = self.0.borrow().grid();
        let mut s = self.0.borrow_mut();
        let cut = s.cut;
        let strip = cut.style == Style::Filmstrip;
        if grid || strip {
            s.ring = None;
            s.ghosts = None;
        } else {
            let (small, big) = (cut.size("side"), cut.size("big"));
            if s.ring.is_none() { s.ring = outline(big.0, big.1, sf, cut, false); }
            if s.ghosts.is_none() { s.ghosts = outline(small.0, small.1, sf, cut, true).zip(outline(big.0, big.1, sf, cut, true)); }
        }
        let seen = if strip { Some(s.strip().near(s.items.len(), s.pointed)) } else { grid.then(|| s.layout().seen(s.items.len(), s.scroll.target(), 1)) };
        let wanted = Previews::new(&s.items, s.pointed, seen, cut.style);
        s.big.retain(|path, _| wanted.keeps(path, "big"));
        s.side.retain(|path, _| wanted.keeps(path, "side"));
        s.thumbs.retain(|path, _| wanted.keeps(path, "grid"));
        let mut jobs: Vec<Job> = Vec::new();
        for (path, kind) in &wanted.0 {
            let have = match *kind {
                "big" => s.big.contains_key(path),
                "side" => s.side.contains_key(path),
                _ => s.thumbs.contains_key(path),
            };
            if have || s.pending.contains(&format!("{kind}:{path}")) { continue; }
            match jobs.last_mut().filter(|j| j.path == *path) {
                Some(j) => j.kinds.push(kind),
                None => jobs.push(Job { path: path.clone(), kinds: vec![kind] }),
            }
        }
        s.wanted = wanted;
        s.queue = jobs;
        drop(s);
        self.pump();
    }

    fn pump(&self) {
        loop {
            let canvas = self.0.borrow().canvas.clone();
            let sf = canvas.scale_factor().max(1) as f64;
            let job = {
                let mut s = self.0.borrow_mut();
                if !s.open || s.busy >= WORKERS || s.queue.is_empty() {
                    return;
                }
                let job = s.queue.remove(0);
                s.busy += 1;
                for kind in &job.kinds {
                    s.pending.push(format!("{kind}:{}", job.path));
                }
                job
            };
            self.fetch(job, sf);
        }
    }

    fn fetch(&self, job: Job, sf: f64) {
        let bundled = job.path.ends_with("/digit-still.png") && wallpaper::bundled().as_ref() == Some(&job.path);
        let accent = if bundled {
            kit::style::custom_accent(&self.0.borrow().app.prefs.borrow().ui_accent).map(|a| a.0)
        } else { None };
        let cut = self.0.borrow().cut;
        let weak = Rc::downgrade(&self.0);
        glib::spawn_future_local(async move {
            let Job { path, kinds } = job;
            let file = path.clone();
            let want = kinds.clone();
            let made = gio::spawn_blocking(move || cards(&file, &want, sf, cut, accent)).await.unwrap_or_default();
            let Some(state) = weak.upgrade() else { return };
            {
                let mut s = state.borrow_mut();
                for kind in &kinds {
                    let tag = format!("{kind}:{path}");
                    s.pending.retain(|p| *p != tag);
                }
                s.busy = s.busy.saturating_sub(1);
                if s.cut != cut {
                    // Cut the other way since: asked for again in the new shape.
                    drop(s);
                    Picker(state).request_thumbs();
                    return;
                }
                if bundled && s.open && accent != kit::style::custom_accent(&s.app.prefs.borrow().ui_accent).map(|a| a.0) {
                    drop(s);
                    Picker(state).request_thumbs();
                    return;
                }
                if s.open {
                    let now = glib::monotonic_time();
                    let warm = s.fade.value(now) < 0.05;
                    for (kind, t) in made {
                        if !s.wanted.keeps(&path, kind) { continue; }
                        match kind {
                            "big" => s.big.insert(path.clone(), t),
                            "side" => s.side.insert(path.clone(), t),
                            _ => s.thumbs.insert(path.clone(), t),
                        };
                        if !warm {
                            s.born.insert(format!("{kind}:{path}"), now);
                        }
                    }
                }
            }
            let me = Picker(state);
            me.kick();
            me.pump();
        });
    }

    fn hit(&self, x: f64, y: f64) -> Option<Hit> {
        let s = self.0.borrow();
        let p = graphene::Point::new(x as f32, y as f32);
        s.hits.iter().rev().find(|(_, r)| r.contains_point(&p)).map(|(h, _)| *h).or_else(|| s.fanned(x, y).map(Hit::Card))
    }

    fn hover(&self, hit: Option<Hit>) {
        {
            let mut s = self.0.borrow_mut();
            if s.hover == hit {
                return;
            }
            s.hover = hit;
            let keys: Vec<Hit> = hit.into_iter().collect();
            s.feel.hover(&keys, glib::monotonic_time());
        }
        self.kick();
    }

    fn kick(&self) {
        let (canvas, already) = {
            let mut s = self.0.borrow_mut();
            let already = s.ticking;
            s.ticking = true;
            (s.canvas.clone(), already)
        };
        if already {
            return;
        }
        let weak: Weak<RefCell<State>> = Rc::downgrade(&self.0);
        canvas.add_tick_callback(move |w, clock| {
            let Some(state) = weak.upgrade() else { return glib::ControlFlow::Break };
            let now = clock.frame_time();
            let (window, open, region, size, app) = {
                let s = state.borrow();
                (s.window.clone(), s.open, s.region, s.size, s.app.clone())
            };
            if open != region && let Some(surface) = window.surface() {
                let r = if open { cairo::RectangleInt::new(0, 0, size.0 as i32, size.1 as i32) } else { cairo::RectangleInt::new(0, 0, 1, 1) };
                surface.set_input_region(Some(&cairo::Region::create_rectangle(&r)));
                state.borrow_mut().region = open;
            }
            let palette_moving = app.palette_moving(now);
            let busy = {
                let mut s = state.borrow_mut();
                let busy = s.step(now) || palette_moving;
                if !busy { s.ticking = false; }
                busy
            };
            if !busy && !open {
                let (window, later) = (window.clone(), weak.clone());
                glib::idle_add_local_once(move || {
                    let still_closed = later.upgrade().is_some_and(|state| !state.borrow().open);
                    if still_closed { window.set_visible(false); }
                });
                draw::forget(w);
                App::trim();
            }
            w.queue_draw();
            if busy { glib::ControlFlow::Continue } else { glib::ControlFlow::Break }
        });
    }
}

impl State {
    fn layout(&self) -> Grid {
        Grid::new(self.size.0, self.size.1)
    }

    /// Brings the chosen picture into the grid's view and the ring to it, gliding from `now`, or
    /// at once.
    fn show_pointed(&mut self, now: Option<i64>) {
        let grid = self.layout();
        let scroll = grid.showing(self.pointed, self.items.len(), self.scroll.target());
        let (x, y) = grid.at(self.pointed);
        match now.filter(|_| !motion::reduced()) {
            Some(now) => {
                self.scroll.go(scroll, now, 260, motion::STANDARD);
                self.ring_at.0.go(x, now, 260, motion::EMPHASIZED_DECEL);
                self.ring_at.1.go(y, now, 260, motion::EMPHASIZED_DECEL);
            }
            None => {
                self.scroll.set(scroll);
                self.ring_at.0.set(x);
                self.ring_at.1.set(y);
            }
        }
    }

    fn grid(&self) -> bool {
        self.cut.style == Style::Grid
    }

    /// Why no picture shows.
    fn nothing(&self) -> &'static str {
        if self.all.is_empty() { "No pictures in the wallpaper folder" } else { "Nothing matches" }
    }

    fn step(&mut self, now: i64) -> bool {
        self.born.retain(|_, t| !motion::reduced() && motion::since(*t, now, BORN) < BORN);
        let moving = [&self.fade, &self.focus, &self.rise, &self.scroll, &self.ring_at.0, &self.ring_at.1, &self.search].iter().any(|t| !t.settled(now)) || !self.born.is_empty() || self.feel.busy(now);
        if !moving && !self.open {
            self.thumbs.clear();
            self.thumbs.shrink_to_fit();
            self.big.clear();
            self.side.clear();
            self.born.clear();
            self.queue.clear();
            self.wanted = Previews::default();
            self.items = Rc::default();
            self.all = Rc::default();
        }
        moving
    }

    fn arrived(&self, kind: &str, path: &str, now: i64) -> f64 {
        if motion::reduced() {
            return 1.0;
        }
        self.born.get(&format!("{kind}:{path}")).map_or(1.0, |t| motion::STANDARD.at((motion::since(*t, now, BORN) as f64 / BORN as f64).clamp(0.0, 1.0)))
    }

    fn texture(&self, s: &gtk::Snapshot, path: &str, x: f64, y: f64, w: f64, h: f64, now: i64) {
        if let Some(t) = self.thumbs.get(path) {
            let (tw, th) = (t.width() as f64, t.height() as f64);
            let c = (w / tw).max(h / th);
            let bounds = graphene::Rect::new((x + (w - tw * c) / 2.0) as f32, (y + (h - th * c) / 2.0) as f32, (tw * c) as f32, (th * c) as f32);
            let a = self.arrived("grid", path, now);
            if a < 1.0 {
                s.push_opacity(a);
            }
            s.append_scaled_texture(t, gsk::ScalingFilter::Linear, &bounds);
            if a < 1.0 {
                s.pop();
            }
        }
    }

    fn draw(&mut self, s: &gtk::Snapshot, now: i64) {
        let fade = self.fade.value(now).clamp(0.0, 1.0);
        if fade < 0.003 {
            return;
        }
        self.hits.clear();
        self.fan.clear();
        let pal = self.app.palette_at(now);
        let app = self.app.clone();
        let cfg = &app.cfg;
        let canvas = self.canvas.clone();
        let (sw, sh) = self.size;
        let rise = self.rise.value(now).clamp(0.0, 1.2);
        s.push_opacity(fade);
        let ink = pal.ink_main;
        let style = self.cut.style;
        let grid = self.grid().then(|| self.layout());
        let top = ((sh - BAND) / 2.0).round();
        let cy = top + (10.0 + BAR_H + 28.0 + BIG_H / 2.0).round();
        if let Some(grid) = &grid {
            let (x, y, w, h) = grid.panel;
            let y = y + ((1.0 - rise) * 28.0).round();
            let panel = rounded(x, y, w, h, PANEL_R * app.round());
            s.append_outset_shadow(&panel, &gdk::RGBA::new(0.0, 0.0, 0.0, 0.34), 0.0, 10.0, 0.0, 30.0);
            draw::fill(s, &panel, pal.body.alpha(1.0));
            self.hits.push((Hit::Bar, *panel.bounds()));
            s.push_rounded_clip(&panel);
            self.draw_grid(s, now, grid, y - grid.panel.1, &pal);
            s.pop();
            self.draw_bar(s, now, sw / 2.0, y + INSET - 8.0, &pal, false);
        } else if style == Style::Filmstrip {
            self.draw_strip(s, now, rise, &pal);
            s.pop();
            return;
        } else {
            let top = if style == Style::Fan { Fan::new(sw, sh).top() - 52.0 - BAR_H - 20.0 } else { top };
            self.draw_bar(s, now, sw / 2.0, top + (10.0 + (1.0 - rise) * -14.0).round(), &pal, true);
        }
        // Where the name goes, or the word that there is nothing.
        let under = if style == Style::Fan { Fan::new(sw, sh).top() - 52.0 } else { cy + BIG_H / 2.0 + 18.0 };
        if self.items.is_empty() {
            let msg = self.nothing();
            let cy = if style == Style::Fan { under + 18.0 } else { cy };
            let w = draw::width(&canvas, cfg, msg, 15.0, Face::Text(520)) + 36.0;
            if grid.is_none() {
                draw::fill(s, &rounded((sw - w) / 2.0, cy - 20.0, w, 40.0, 14.0 * app.round()), pal.body.alpha(0.92));
            }
            draw::text(s, &canvas, cfg, msg, 15.0, Face::Text(520), pal.ink_meta, 0.0, if grid.is_some() { sh / 2.0 } else { cy }, sw, pango::Alignment::Center);
        } else if grid.is_none() {
            match style {
                Style::Fan => self.draw_fan(s, now, rise.min(1.0)),
                Style::Deck => self.draw_deck(s, now, cy, rise.min(1.0)),
                _ => self.draw_carousel(s, now, cy, rise),
            }
            if let Some(path) = self.items.get(self.pointed) {
                // On a piece of its own: what is under it may be anything.
                let name = name_of(path);
                let count = format!("{} / {}", self.pointed + 1, self.items.len());
                let (nw, kw) = (draw::width(&canvas, cfg, &name, 14.0, Face::Text(560)).min(420.0).ceil(), draw::width(&canvas, cfg, &count, 12.5, Face::Number(450)).ceil());
                let w = nw + kw + 14.0 + 32.0;
                let (x, y) = (((sw - w) / 2.0).round(), under.round());
                draw::fill(s, &rounded(x, y, w, 36.0, 14.0 * app.round()), pal.body.alpha(0.92));
                draw::text(s, &canvas, cfg, &name, 14.0, Face::Text(560), ink, x + 16.0, y + 18.0, nw + 2.0, pango::Alignment::Left);
                draw::text(s, &canvas, cfg, &count, 12.5, Face::Number(450), pal.ink_meta, x + 16.0 + nw + 14.0, y + 18.0, kw + 2.0, pango::Alignment::Left);
            }
        }
        s.pop();
    }

    /// The bar around `cx` at `y`: one at random, their colors and, once something is
    /// typed, the search. `own`: on a piece of its own, over anything. Returns how wide it is.
    fn draw_bar(&mut self, s: &gtk::Snapshot, now: i64, cx: f64, y: f64, pal: &kit::palette::Palette, own: bool) -> f64 {
        const SEARCH: f64 = 176.0;
        const APART: f64 = 14.0;
        let app = self.app.clone();
        let cfg = &app.cfg;
        let canvas = self.canvas.clone();
        let ink = pal.ink_main;
        let step = CHIP + 6.0;
        let out = self.search.value(now).clamp(0.0, 1.0);
        let w = 10.0 + step + APART - 6.0 + HUES.len() as f64 * step + 4.0 + (SEARCH + 6.0) * out;
        let bx = (cx - w / 2.0).round();
        if own {
            let bar = rounded(bx, y, w, BAR_H, 16.0 * app.round());
            draw::fill(s, &bar, pal.body.alpha(0.92));
            self.hits.push((Hit::Bar, *bar.bounds()));
        }
        let mid = y + BAR_H / 2.0;
        let mut x = bx + 8.0;
        let buttons = self.feel.clone();
        let radius = 10.0 * app.round();
        let chip = |s: &gtk::Snapshot, hit: Hit, x: f64, w: f64, on: bool, rest: f64, inside: &dyn Fn(Rgb)| {
            let r = rounded(x, mid - CHIP / 2.0 - 1.0, w, CHIP + 2.0, radius);
            let lit = buttons.on(hit, on, now);
            let cx = x + w / 2.0;
            feel::scaled(s, buttons.scale(hit, feel::PILL, now), cx, mid, || {
                feel::flood(s, &r, ink.alpha(rest + 0.08 * buttons.glow(hit, now)), pal.accent, lit, cx, mid);
                inside(pal.on_accent.mix(ink, lit));
            });
            *r.bounds()
        };
        let (hit, middle) = (Hit::Shuffle, x + CHIP / 2.0);
        let r = chip(s, hit, x, CHIP, false, 0.0, &|ink| feel::scaled(s, buttons.icon(hit, "shuffle", now), middle, mid, || draw::icon(s, &canvas, cfg, "shuffle", 18.0, false, ink, middle, mid)));
        self.hits.push((hit, r));
        x += step;
        x += APART - 6.0;
        // Round, and smaller than the buttons: they only narrow down what's there.
        for (i, (_, hex)) in HUES.iter().enumerate() {
            let c = Rgb::hex(hex).unwrap_or(pal.accent);
            let hit = Hit::Hue(i);
            let on = buttons.on(hit, self.hue == Some(i), now).max(0.5 * buttons.glow(hit, now));
            let (dot, middle) = (18.0, x + CHIP / 2.0);
            feel::scaled(s, buttons.scale(hit, feel::SMALL, now), middle, mid, || {
                if on > 0.01 {
                    let ring = dot + 8.0 * on;
                    draw::fill(s, &rounded(middle - ring / 2.0, mid - ring / 2.0, ring, ring, ring / 2.0), feel::faint(ink, on));
                    let gap = dot + 4.0 * on;
                    draw::fill(s, &rounded(middle - gap / 2.0, mid - gap / 2.0, gap, gap, gap / 2.0), pal.body.alpha(1.0));
                }
                draw::fill(s, &rounded(middle - dot / 2.0, mid - dot / 2.0, dot, dot, dot / 2.0), c);
            });
            self.hits.push((hit, graphene::Rect::new(x as f32, (mid - CHIP / 2.0) as f32, step as f32, CHIP as f32)));
            x += step;
        }
        if out <= 0.01 {
            return w;
        }
        x += 4.0;
        let query = self.query.clone();
        // It slides out of the bar's end.
        s.push_clip(&graphene::Rect::new(x as f32, y as f32, (SEARCH * out) as f32, BAR_H as f32));
        let r = chip(s, Hit::Search, x, SEARCH, false, 0.07, &|_| {
            draw::icon(s, &canvas, cfg, "search", 17.0, false, ink, x + 17.0, mid);
            draw::text(s, &canvas, cfg, &query, 13.0, Face::Text(500), ink, x + 32.0, mid, SEARCH - 60.0, pango::Alignment::Left);
            draw::icon(s, &canvas, cfg, "close", 15.0, false, pal.ink_meta, x + SEARCH - 16.0, mid);
        });
        s.pop();
        self.hits.push((Hit::Search, r));
        w
    }

    fn draw_carousel(&mut self, s: &gtk::Snapshot, now: i64, cy: f64, rise: f64) {
        let (sw, _) = self.size;
        let focus = self.focus.value(now);
        let cx = sw / 2.0;
        let lo = (focus - 9.0).floor().max(0.0) as usize;
        let hi = ((focus + 9.0).ceil() as usize).min(self.items.len().saturating_sub(1));
        let mut order: Vec<usize> = (lo..=hi).collect();
        order.sort_by(|a, b| (*b as f64 - focus).abs().partial_cmp(&(*a as f64 - focus).abs()).unwrap_or(std::cmp::Ordering::Equal));
        let (cut, k) = (self.cut, self.cut.lean());
        for i in order {
            let d = i as f64 - focus;
            let t = d.abs();
            let (w, h) = (width_at(t, cut), height_at(t));
            // Rectangles all arrive in the end, or the gaps between them wouldn't be even.
            let late = t * 0.04;
            let enter = (if cut.slanted() { rise - late } else { rise * (1.0 + late) - late }).clamp(0.0, 1.0);
            let x = cx + offset(d, cut) * (0.86 + 0.14 * enter);
            let reach = w + h * k;
            if x + reach < 0.0 || x - reach > sw {
                continue;
            }
            let lift = (1.0 - enter) * 26.0;
            let rect = graphene::Rect::new((x - reach / 2.0) as f32, (cy + lift - h / 2.0) as f32, reach as f32, h as f32);
            let path = &self.items[i];
            let bigness = (1.0 - t).clamp(0.0, 1.0);
            let big = self.big.get(path).filter(|_| bigness > 0.0);
            let side = self.side.get(path);
            let a_side = if side.is_some() { self.arrived("side", path, now) } else { 0.0 };
            let a_big = if big.is_some() { self.arrived("big", path, now) * if side.is_some() { bigness } else { 1.0 } } else { 0.0 };
            let cover = a_side.max(a_big);
            if cover < 1.0 {
                if let Some((small, large)) = &self.ghosts {
                    s.push_opacity(0.07 * (1.0 - cover) * enter);
                    s.append_scaled_texture(if bigness > 0.5 { large } else { small }, gsk::ScalingFilter::Linear, &rect);
                    s.pop();
                }
            }
            let layer = |s: &gtk::Snapshot, tex: &gdk::Texture, a: f64| {
                if a <= 0.003 {
                    return;
                }
                if a < 1.0 {
                    s.push_opacity(a);
                }
                s.append_scaled_texture(tex, gsk::ScalingFilter::Linear, &rect);
                if a < 1.0 {
                    s.pop();
                }
            };
            if let Some(sd) = side {
                if a_big < 1.0 {
                    layer(s, sd, a_side);
                }
            }
            if let Some(b) = big {
                layer(s, b, a_big);
            }
            if t < 0.5 {
                if let Some(r) = &self.ring {
                    s.push_opacity(((0.5 - t) * 1.4).min(0.7));
                    s.append_scaled_texture(r, gsk::ScalingFilter::Linear, &rect);
                    s.pop();
                }
            }
            let hit_w = (w * 0.9).max(40.0);
            self.hits.push((Hit::Card(i), graphene::Rect::new((x - hit_w / 2.0) as f32, (cy - h / 2.0) as f32, hit_w as f32, h as f32)));
        }
    }

    /// The pictures in the grid's panel, `dy` lower than they settle.
    fn draw_grid(&mut self, s: &gtk::Snapshot, now: i64, grid: &Grid, dy: f64, pal: &kit::palette::Palette) {
        let canvas = self.canvas.clone();
        let app = self.app.clone();
        let scroll = self.scroll.value(now).round();
        let (top, high) = grid.view();
        let (top, (cw, ch)) = (top + dy, grid.cell);
        let radius = 13.0 * app.round();
        let feel = self.feel.clone();
        // The ring lies a little outside its picture.
        s.push_clip(&graphene::Rect::new(grid.panel.0 as f32, top as f32 - 5.0, grid.panel.2 as f32, high as f32 + 5.0));
        let items = self.items.clone();
        for i in grid.seen(items.len(), scroll, 0) {
            let path = &items[i];
            let (x, y) = grid.at(i);
            let y = (y - scroll + dy).round();
            let hit = Hit::Card(i);
            let glow = feel.glow(hit, now);
            let card = rounded(x, y, cw, ch, radius);
            feel::scaled(s, feel.scale(hit, feel::TILE, now), x + cw / 2.0, y + ch / 2.0, || {
                draw::fill(s, &card, pal.ink_main.alpha(0.07));
                s.push_rounded_clip(&card);
                self.texture(s, path, x, y, cw, ch, now);
                // Its name, for the one under the pointer or chosen.
                let named = glow.max(if i == self.pointed { 1.0 } else { 0.0 });
                if named > 0.01 {
                    let foot = graphene::Rect::new(x as f32, (y + ch - 44.0) as f32, cw as f32, 44.0);
                    let stop = |at: f32, a: f32| gsk::ColorStop::new(at, gdk::RGBA::new(0.0, 0.0, 0.0, a));
                    s.push_opacity(named);
                    s.append_linear_gradient(&foot, &graphene::Point::new(0.0, foot.y()), &graphene::Point::new(0.0, foot.y() + 44.0), &[stop(0.0, 0.0), stop(1.0, 0.66)]);
                    draw::text(s, &canvas, &app.cfg, &name_of(path), 12.5, Face::Text(540), Rgb::new(1.0, 1.0, 1.0), x + 12.0, y + ch - 15.0, cw - 24.0, pango::Alignment::Left);
                    s.pop();
                }
                s.pop();
                if *path == self.original {
                    let (bx, by) = (x + cw - 20.0, y + 20.0);
                    draw::fill(s, &rounded(bx - 11.0, by - 11.0, 22.0, 22.0, 11.0), pal.accent);
                    draw::icon(s, &canvas, &app.cfg, "check", 15.0, true, pal.on_accent, bx, by);
                }
            });
            let seen = (y.max(top), (y + ch).min(top + high));
            if seen.1 > seen.0 {
                self.hits.push((hit, graphene::Rect::new(x as f32, seen.0 as f32, cw as f32, (seen.1 - seen.0) as f32)));
            }
        }
        if !items.is_empty() {
            let (x, y) = (self.ring_at.0.value(now), self.ring_at.1.value(now) - scroll + dy);
            let ring = rounded(x - 3.0, y - 3.0, cw + 6.0, ch + 6.0, radius + 3.0);
            s.append_border(&ring, &[2.0; 4], &[pal.ink_main.rgba(); 4]);
        }
        s.pop();
        let reach = grid.reach(items.len());
        if reach > 0.0 {
            let track = high - INSET;
            let bar = (track * high / (high + reach)).max(36.0);
            let y = top + (track - bar) * (scroll / reach).clamp(0.0, 1.0);
            draw::fill(s, &rounded(grid.panel.0 + grid.panel.2 - 9.0, y, 4.0, bar, 2.0), pal.ink_main.alpha(0.25));
        }
    }
}

/// A picture's name as it's shown.
fn name_of(path: &str) -> String {
    std::path::Path::new(path).file_stem().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
}

mod imp {
    use super::State;
    use gtk::subclass::prelude::*;
    use gtk::{glib, prelude::*};
    use std::cell::RefCell;
    use std::rc::Weak;

    #[derive(Default)]
    pub struct Canvas {
        pub(super) state: RefCell<Weak<RefCell<State>>>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for Canvas {
        const NAME: &'static str = "DigitPicker";
        type Type = super::Canvas;
        type ParentType = gtk::Widget;
    }

    impl ObjectImpl for Canvas {}

    impl WidgetImpl for Canvas {
        fn snapshot(&self, snapshot: &gtk::Snapshot) {
            let Some(state) = self.state.borrow().upgrade() else { return };
            let Ok(mut s) = state.try_borrow_mut() else {
                self.obj().queue_draw();
                return;
            };
            let now = self.obj().frame_clock().map(|c| c.frame_time()).unwrap_or_else(glib::monotonic_time);
            s.draw(snapshot, now);
        }
    }
}

glib::wrapper! {
    pub struct Canvas(ObjectSubclass<imp::Canvas>)
        @extends gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn previews_follow_focus_and_reject_late_large_images() {
        let items: Vec<_> = (0..80).map(|i| i.to_string()).collect();
        let first = Previews::new(&items, 40, None, Style::Slanted);
        assert_eq!(first.0.iter().filter(|(_, k)| *k == "big").count(), 5);
        assert_eq!(first.0.iter().filter(|(_, k)| *k == "side").count(), 15);
        assert_eq!(first.0[0], ("40".into(), "big"));
        let moved = Previews::new(&items, 43, None, Style::Slanted);
        assert!(!moved.keeps("40", "big") && moved.keeps("40", "side"));
        let grid = Previews::new(&items, 43, Some(42..77), Style::Slanted);
        assert_eq!(grid.0.len(), 35);
        assert!(grid.keeps("43", "grid") && !grid.keeps("43", "side"));
        assert!(Previews::new(&[], 0, None, Style::Slanted).0.is_empty());
        // The deck has the one thrown off and those behind, the fan only small ones.
        let deck = Previews::new(&items, 40, None, Style::Deck);
        assert!(deck.0.iter().all(|(_, k)| *k == "big") && deck.keeps("39", "big") && deck.keeps("44", "big") && deck.0.len() == 6);
        assert!(Previews::new(&items, 40, None, Style::Fan).0.iter().all(|(_, k)| *k == "side"));
    }

    #[test]
    fn hidden_digit_wallpaper_stays_out_even_when_current_or_in_history() {
        let mut items = vec!["/digit.png".to_owned(), "/mine/digit.png".to_owned()];
        include_current(&mut items, "/digit.png", Some("/digit.png"));
        assert_eq!(items, ["/mine/digit.png"]);
        include_current(&mut items, "/digit.png", Some("/digit.png"));
        assert_eq!(items, ["/mine/digit.png"]);
        include_current(&mut items, "/digit.png", None);
        assert_eq!(items, ["/digit.png", "/mine/digit.png"]);
    }

    #[test]
    fn a_picture_set_from_elsewhere_is_no_wallpaper_of_yours() {
        let paths = |names: &[&str]| names.iter().map(|n| n.to_string()).collect::<Vec<_>>();
        let list = yours(paths(&["/else/photo.png", "/walls/b.png", "/digit.png"]), Some("/digit.png".into()), paths(&["/walls/a.png", "/walls/b.png"]));
        assert_eq!(list, ["/walls/b.png", "/digit.png", "/walls/a.png"]);
        // Only while it's set is it there, first.
        let mut shown = list.clone();
        include_current(&mut shown, "/else/photo.png", None);
        assert_eq!(shown[0], "/else/photo.png");
    }

    #[test]
    fn the_row_has_rectangles_unless_slanted_is_chosen_and_follows_roundness() {
        let read = |text: &str| Cut::read(&text.parse().unwrap());
        let (slanted, straight) = (read("picker_style = 'slanted'"), read(""));
        assert!(slanted.slanted() && read("picker_style = 'slanted'\npicker_grid = true") == slanted && straight.style == Style::Rectangle);
        assert_eq!(read("picker_grid = true").style, Style::Grid, "the switch it used to be");
        let (a, b) = (card_box("big", 1.0, slanted), card_box("big", 1.0, straight));
        assert!((a.0 - b.0).abs() <= 2 && a.1 == b.1 && b.2 == 0.0, "{a:?} {b:?}");
        let square = read("picker_style = 'rectangle'\nui_round = 0.15");
        assert!(square.radius() < straight.radius() && slanted.radius() < straight.radius());
        let tags: std::collections::HashSet<_> = [slanted, straight, square, read("picker_style = 'slanted'\nui_round = 0.15")].map(|c| card_tag("big", 1.0, c)).into();
        assert_eq!(tags.len(), 4, "none is taken for another from the stash");
        for cut in [slanted, straight] {
            assert_eq!(offset(0.0, cut), 0.0);
            assert_eq!(offset(2.0, cut), -offset(-2.0, cut));
        }
        // No rectangle is under another, wherever the row is on its way.
        for step in 0..=20 {
            for i in -9..9 {
                let (a, b) = (i as f64 + step as f64 / 20.0, i as f64 + 1.0 + step as f64 / 20.0);
                let gap = offset(b, straight) - offset(a, straight) - (width_at(a.abs(), straight) + width_at(b.abs(), straight)) / 2.0;
                assert!((gap - GAP).abs() < 2.0, "{a} {b}: {gap}");
            }
        }
    }

    #[test]
    fn the_grid_fits_any_screen_and_scrolls_to_what_is_chosen() {
        for (sw, sh) in [(800.0, 600.0), (1366.0, 768.0), (1920.0, 1080.0), (3440.0, 1440.0), (1080.0, 1920.0)] {
            let grid = Grid::new(sw, sh);
            let (x, y, w, h) = grid.panel;
            assert!(x >= 0.0 && y >= 0.0 && x + w <= sw && y + h <= sh, "{sw}x{sh}");
            let last = grid.at(grid.cols - 1).0 + grid.cell.0;
            assert!(last <= x + w - INSET + 1.0 && last > x + w - INSET - grid.cols as f64, "{sw}x{sh} {last}");
            for n in [1, 7, 90] {
                for i in 0..n {
                    let scroll = grid.showing(i, n, 0.0);
                    assert!((0.0..=grid.reach(n)).contains(&scroll));
                    let (top, high) = grid.view();
                    let at = grid.at(i).1 - scroll;
                    assert!(at >= top - 0.5 && at + grid.cell.1 <= top + high + 0.5, "{sw}x{sh} {i} of {n}");
                    assert!(grid.seen(n, scroll, 0).contains(&i));
                }
            }
            // What is in view already stays where it is.
            assert_eq!(grid.showing(grid.cols - 1, 90, 0.0), 0.0);
        }
    }

    #[test]
    fn wallpaper_paths_keep_history_and_directory_order_without_duplicates() {
        assert_eq!(unique_paths(["recent", "a", "recent", "b", "a"].map(str::to_string)), ["recent", "a", "b"]);
    }
}
