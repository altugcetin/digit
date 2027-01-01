use crate::downloads::Center;
use crate::groups::{self, Dates, Page, Sections, Slice};
use crate::{ops, search, thumbs};
use gtk::{gdk, gio, glib, pango, prelude::*};
use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};
use std::time::{Duration, Instant};

pub const ATTRS: &str = "standard::name,standard::display-name,standard::edit-name,standard::type,standard::size,standard::icon,standard::fast-content-type,standard::is-hidden,standard::is-backup,standard::is-symlink,standard::target-uri,time::modified,time::created,access::can-write,access::can-trash,access::can-rename,trash::orig-path,trash::deletion-date,unix::mode";
pub const SIZES: [i32; 6] = [40, 56, 72, 96, 128, 176];
/// The list's icon sizes, in as many steps as the grid's: the slider walks either.
pub const LIST_SIZES: [i32; 6] = [16, 22, 28, 34, 40, 48];

/// The square an icon of `px` sits in, its hover and selection behind it: a margin that grows
/// only a little with the icon, so a big icon's name stays close under it.
fn square(px: i32) -> i32 {
    px + 2 * (px / 14).clamp(5, 10)
}
// Match the desktop cell, regardless of Files zoom or grid/list allocation.
const DRAG_ICON: f64 = 64.0;
const DRAG_CELL: (f64, f64) = (112.0, 116.0);
const DRAG_NAME_Y: f64 = DRAG_ICON + 6.0;
type DragRect = (f64, f64, f64, f64);

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum View {
    Grid,
    List,
}

pub struct Pane {
    pub root: gtk::Box,
    /// The Download Center, in place of the views, and what's coming in on top of Downloads.
    pub center: Rc<Center>,
    pub strip: Rc<Center>,
    status_bar: gtk::Box,
    rename_generation: Cell<u64>,
    rename_layer: gtk::Overlay,
    /// The name being edited in place: it wraps onto more lines as the name needs.
    editor: gtk::TextView,
    editor_frame: gtk::ScrolledWindow,
    renaming: RefCell<Option<gio::FileInfo>>,
    rename_label: RefCell<Option<glib::WeakRef<gtk::Widget>>>,
    pub dir: Rc<crate::listing::Listing>,
    filter: gtk::CustomFilter,
    filtered: gtk::FilterListModel,
    pub sorted: gtk::SortListModel,
    /// `sorted`, with the folders opened in the list in place: what the views show.
    tree: gtk::TreeListModel,
    /// The tree's rows in groups by date, when the folder is grouped.
    sections: Sections,
    dates: Rc<Dates>,
    /// Puts the groups in order, before the folders and the column sorted by.
    grouper: gtk::CustomSorter,
    /// The icon view of a grouped folder, in place of `grid`.
    page: Page,
    /// The row a range picked with Shift starts from, in a grouped icon view.
    anchor: Rc<Cell<u32>>,
    /// Counts the scrolls to an item there, and whether the last is still on its way.
    bringing: Rc<Cell<(u64, bool)>>,
    pub sel: gtk::MultiSelection,
    grid: gtk::GridView,
    list: gtk::ColumnView,
    columns: RefCell<Vec<gtk::ColumnViewColumn>>,
    stack: gtk::Stack,
    empty: gtk::Box,
    status: gtk::Label,
    /// The icon size slider, and its smaller and larger buttons.
    sizes: gtk::Scale,
    zoom_steps: (gtk::Button, gtk::Button),
    location: RefCell<gio::File>,
    history: RefCell<Vec<gio::File>>,
    future: RefCell<Vec<gio::File>>,
    query: Rc<RefCell<String>>,
    hidden: Rc<Cell<bool>>,
    typed: RefCell<(String, Instant)>,
    zoom: Cell<usize>,
    /// The list's icon size, a step of [`LIST_SIZES`].
    list_zoom: Cell<usize>,
    /// Bumped by each zoom, so an older zoom animation steps aside.
    zoom_gen: Cell<u64>,
    view: Cell<View>,
    found: gio::ListStore,
    hunt: RefCell<Option<gio::Cancellable>>,
    hunt_source: RefCell<Option<glib::SourceId>>,
    hunt_debounce: RefCell<Option<glib::SourceId>>,
    hunt_generation: Cell<u64>,
    search_cache: RefCell<Option<search::Cache>>,
    pub cut: Rc<RefCell<Vec<String>>>,
    pending: RefCell<Option<String>>,
    /// A just-created item to rename in place as soon as it shows up in the view.
    rename_new: RefCell<Option<String>>,
    /// A model change is waiting for the views to have taken it in (see `after_change`).
    changing: Cell<bool>,
    /// A folder just opened stays at its top while it's read and sorted, until scrolled.
    top: Cell<bool>,
    dragging: RefCell<Vec<gio::FileInfo>>,
    /// Above the views: the pictures their motions are drawn with (see `fx`).
    layer: crate::fx::Canvas,
    /// A change made here that shows at once, without the items gliding.
    hush: Cell<bool>,
    /// The items on screen were taken in before a change, and glide once it's laid out.
    gliding: Cell<bool>,
}

/// What a folder opened in the list holds: its listing, through the same filter and order as
/// the folder shown. GTK asks for this of every folder it shows, only to learn whether it
/// opens, and lets go of the answer at once; so the folder is read only if the model is still
/// held a moment later, which means its row was opened.
fn branch(filter: gtk::CustomFilter, order: gtk::MultiSorter) -> impl Fn(&glib::Object) -> Option<gio::ListModel> + 'static {
    move |o| {
        let info = o.downcast_ref::<gio::FileInfo>()?;
        if !is_dir(info) {
            return None;
        }
        let dir = target_of(info)?;
        let filtered = gtk::FilterListModel::new(None::<gio::ListModel>, Some(filter.clone()));
        let sorted = gtk::SortListModel::new(Some(filtered.clone()), Some(order.clone()));
        let held = sorted.downgrade();
        glib::idle_add_local_once(move || {
            let Some(sorted) = held.upgrade() else { return };
            let listing = crate::listing::Listing::new(ATTRS, &dir);
            filtered.set_model(Some(listing.model()));
            kit::tag::set(&sorted, "digit-listing", listing);
        });
        Some(sorted.upcast())
    }
}


/// The file a row of the views stands for.
fn row_info(row: Option<glib::Object>) -> Option<gio::FileInfo> {
    row.and_downcast::<gtk::TreeListRow>()?.item().and_downcast::<gio::FileInfo>()
}

fn position(item: &glib::WeakRef<glib::Object>) -> Option<u32> {
    let o = item.upgrade()?;
    let pos = if let Some(li) = o.downcast_ref::<gtk::ListItem>() {
        // In the grid of one group, among that group's.
        let slice = kit::tag::get::<glib::WeakRef<Slice>>(li, "digit-slice").and_then(|s| s.upgrade());
        slice.map_or(li.position(), |s| li.position().saturating_add(s.start()))
    } else { o.downcast_ref::<gtk::ColumnViewCell>()?.position() };
    (pos != gtk::INVALID_LIST_POSITION).then_some(pos)
}

pub fn file_of(info: &gio::FileInfo) -> Option<gio::File> {
    info.attribute_object("standard::file").and_downcast::<gio::File>()
}

pub fn target_of(info: &gio::FileInfo) -> Option<gio::File> {
    match info.attribute_string("standard::target-uri") {
        Some(t) if !t.is_empty() => Some(gio::File::for_uri(&t)),
        _ => file_of(info),
    }
}

pub fn is_dir(info: &gio::FileInfo) -> bool {
    matches!(info.file_type(), gio::FileType::Directory | gio::FileType::Mountable)
}

pub fn kind(info: &gio::FileInfo) -> String {
    if is_dir(info) {
        return "Folder".into();
    }
    let ct = info.attribute_string("standard::fast-content-type").map(|s| s.to_string()).unwrap_or_default();
    if ct.is_empty() {
        return "File".into();
    }
    gio::content_type_get_description(&ct).to_string()
}

pub fn size_text(bytes: u64) -> String {
    glib::format_size(bytes).to_string()
}

pub fn when(t: &glib::DateTime) -> String {
    let Ok(now) = glib::DateTime::now_local() else { return String::new() };
    let Ok(t) = t.to_local() else { return String::new() };
    let clock = kit::clock::format();
    let fmt = if t.ymd() == now.ymd() {
        format!("Today {clock}")
    } else if t.year() == now.year() {
        format!("%e %b {clock}")
    } else {
        "%e %b %Y".into()
    };
    t.format(&fmt).map(|s| s.trim().to_string()).unwrap_or_default()
}

fn key(info: &gio::FileInfo) -> String {
    if let Some(k) = info.attribute_string("digit::key") {
        return k.to_string();
    }
    let k = natural(&info.display_name());
    info.set_attribute_string("digit::key", &k);
    k
}

pub fn natural(name: &str) -> String {
    let mut out = String::with_capacity(name.len() + 16);
    let mut digits = String::new();
    let flush = |digits: &mut String, out: &mut String| {
        if !digits.is_empty() {
            let trimmed = digits.trim_start_matches('0');
            out.push_str(&format!("{:0>20}", if trimmed.is_empty() { "0" } else { trimmed }));
            digits.clear();
        }
    };
    for c in name.chars() {
        if c.is_ascii_digit() {
            digits.push(c);
        } else {
            flush(&mut digits, &mut out);
            out.extend(c.to_lowercase());
        }
    }
    flush(&mut digits, &mut out);
    out
}

fn modified(info: &gio::FileInfo) -> i64 {
    info.modification_date_time().map(|d| d.to_unix()).unwrap_or(0)
}

fn order<T: Ord>(a: T, b: T) -> gtk::Ordering {
    a.cmp(&b).into()
}

fn infos(a: &glib::Object, b: &glib::Object) -> Option<(gio::FileInfo, gio::FileInfo)> {
    Some((a.clone().downcast::<gio::FileInfo>().ok()?, b.clone().downcast::<gio::FileInfo>().ok()?))
}

fn sorter(f: impl Fn(&gio::FileInfo, &gio::FileInfo) -> gtk::Ordering + 'static) -> gtk::CustomSorter {
    gtk::CustomSorter::new(move |a, b| match infos(a, b) {
        Some((a, b)) => f(&a, &b),
        None => gtk::Ordering::Equal,
    })
}

pub fn icon_for(info: &gio::FileInfo) -> gio::Icon {
    info.icon().unwrap_or_else(|| gio::ThemedIcon::new(if is_dir(info) { "folder" } else { "text-x-generic" }).upcast())
}

// Factory children are tagged in attach(); walk only realized widgets, never the
// model's offscreen items. A list tag covers its icon + name cell, not metadata.
fn item_widgets(view: &gtk::Widget) -> Vec<(u32, gtk::Widget)> {
    fn visit(widget: &gtk::Widget, out: &mut Vec<(u32, gtk::Widget)>) {
        if let Some(item) = kit::tag::get::<glib::WeakRef<glib::Object>>(widget, "digit-item") {
            if let Some(pos) = position(&item) {
                out.push((pos, widget.clone()));
            }
            return;
        }
        let mut child = widget.first_child();
        while let Some(w) = child {
            child = w.next_sibling();
            visit(&w, out);
        }
    }
    let mut out = Vec::new();
    visit(view, &mut out);
    out
}

fn stack_offset(index: usize) -> f64 {
    index.min(2) as f64 * 8.0
}

fn preview_regions(artwork: (f64, f64), name_height: f64) -> [DragRect; 2] {
    [((DRAG_CELL.0 - artwork.0) / 2.0, (DRAG_ICON - artwork.1) / 2.0, artwork.0, artwork.1),
     (6.0, DRAG_NAME_Y, DRAG_CELL.0 - 12.0, name_height)]
}

fn artwork_size(aspect: f64, size: f64) -> (f64, f64) {
    if !aspect.is_finite() || aspect <= 0.0 {
        (size, size)
    } else if aspect > 1.0 {
        (size, size / aspect)
    } else {
        (size * aspect, size)
    }
}

/// Preserve the relative press inside the artwork or name. Padding and list
/// metadata have no counterpart on the card: use the nearest content edge.
fn preview_grab(pointer: (f64, f64), source: [DragRect; 2], target: [DragRect; 2]) -> (f64, f64) {
    let nearest = |r: DragRect| (pointer.0.clamp(r.0, r.0 + r.2), pointer.1.clamp(r.1, r.1 + r.3));
    let distance = |r| {
        let p = nearest(r);
        (pointer.0 - p.0).powi(2) + (pointer.1 - p.1).powi(2)
    };
    let index = usize::from(distance(source[1]) < distance(source[0]));
    let (x, y, w, h) = source[index];
    let (tx, ty, tw, th) = target[index];
    let p = nearest(source[index]);
    (tx + (p.0 - x) / w.max(1.0) * tw, ty + (p.1 - y) / h.max(1.0) * th)
}

/// An item's name: its label, not the glyph a column's row ends with.
fn name_label(widget: &gtk::Widget) -> Option<gtk::Widget> {
    let mut child = widget.first_child();
    while let Some(c) = child {
        if c.is::<gtk::Label>() && !c.has_css_class("sym") {
            return Some(c);
        }
        child = c.next_sibling();
    }
    widget.last_child()
}

fn item_image(widget: &gtk::Widget) -> Option<gtk::Image> {
    let first = widget.first_child()?;
    first.clone().downcast::<gtk::Image>().ok()
        .or_else(|| first.first_child().and_downcast::<gtk::Image>())
}

#[derive(Debug)]
struct DragGeometry {
    size: (f64, f64),
    hotspot: (i32, i32),
    shift: (f64, f64),
}

/// Align outer bounds to device pixels; keep drawing and the hotspot logical.
fn drag_geometry(sizes: &[(f64, f64)], grab: (f64, f64), badge: Option<(f64, f64)>, scale: i32) -> DragGeometry {
    let scale = scale.max(1) as f64;
    let mut min = (0.0_f64.min(grab.0), 0.0_f64.min(grab.1));
    let mut max = (grab.0, grab.1);
    for (i, &(w, h)) in sizes.iter().take(3).enumerate() {
        let offset = stack_offset(i);
        max.0 = max.0.max(w + offset);
        max.1 = max.1.max(h + offset);
    }
    if let (Some(&(w, _)), Some((bw, bh))) = (sizes.first(), badge) {
        min.0 = min.0.min(w - bw);
        max.1 = max.1.max(bh);
    }
    min = ((min.0 * scale).floor() / scale, (min.1 * scale).floor() / scale);
    max = ((max.0 * scale).ceil() / scale, (max.1 * scale).ceil() / scale);
    let hotspot = ((grab.0 - min.0).round() as i32, (grab.1 - min.1).round() as i32);
    let shift = (hotspot.0 as f64 - grab.0, hotspot.1 as f64 - grab.1);
    // Fractional compensation can extend either edge by up to half a logical px.
    // Reserve a pixel around all contents so nothing is clipped.
    DragGeometry {
        size: ((max.0 - min.0 + 2.0).ceil(), (max.1 - min.1 + 2.0).ceil()),
        hotspot: (hotspot.0 + 1, hotspot.1 + 1),
        shift: (shift.0 + 1.0, shift.1 + 1.0),
    }
}

impl Pane {
    pub fn new(start: &gio::File) -> Rc<Pane> {
        let dir = crate::listing::Listing::new(ATTRS, start);
        let query: Rc<RefCell<String>> = Rc::new(RefCell::new(String::new()));
        let hidden = Rc::new(Cell::new(kit::prefs::flag(&kit::prefs::read(), "files_hidden", false)));
        let (q, h) = (query.clone(), hidden.clone());
        let filter = gtk::CustomFilter::new(move |o| {
            let Some(info) = o.downcast_ref::<gio::FileInfo>() else { return false };
            if !h.get() && (info.is_hidden() || info.is_backup()) {
                return false;
            }
            let q = q.borrow();
            q.is_empty() || search::matches(&info.display_name(), &q)
        });
        let filtered = gtk::FilterListModel::new(Some(dir.model().clone()), Some(filter.clone()));
        // In one step: done in parts, a folder shows unsorted and then reorders before the eyes.
        let folders = sorter(|a, b| order(!is_dir(a), !is_dir(b)));
        let dates = Rc::new(Dates::default());
        dates.set(groups::of(start, &groups::saved()));
        let d = dates.clone();
        let grouper = sorter(move |a, b| if d.by().is_some() { order(d.rank(a), d.rank(b)) } else { gtk::Ordering::Equal });
        let multi = gtk::MultiSorter::new();
        multi.append(grouper.clone());
        multi.append(folders.clone());
        // A folder opened in place isn't grouped in itself.
        let inner = gtk::MultiSorter::new();
        inner.append(folders);
        let sorted = gtk::SortListModel::new(Some(filtered.clone()), Some(multi.clone()));

        // The list opens folders in place as a tree; the grid shows the same model with every
        // folder closed, so a position means the same item in either view.
        // Told of each change to the folder before the views are, while they still show what
        // was there (folders opened in the list change only the tree, and don't glide).
        let told: Rc<RefCell<Weak<Pane>>> = Rc::new(RefCell::new(Weak::new()));
        let t = told.clone();
        sorted.connect_items_changed(move |_, _, removed, added| {
            let p = t.borrow().upgrade();
            if let Some(p) = p {
                p.before_change(removed, added);
            }
        });
        let tree = gtk::TreeListModel::new(sorted.clone(), false, false, branch(filter.clone(), inner.clone()));
        let sections = Sections::new(&tree, dates.clone());
        let sel = gtk::MultiSelection::new(Some(sections.clone()));
        let grid = gtk::GridView::new(Some(sel.clone()), None::<gtk::ListItemFactory>);
        grid.set_enable_rubberband(true);
        grid.set_max_columns(64);
        grid.set_min_columns(1);
        grid.add_css_class("grid");
        let list = gtk::ColumnView::new(Some(sel.clone()));
        list.set_enable_rubberband(true);
        list.set_show_column_separators(false);
        list.set_reorderable(false);
        list.add_css_class("list");
        let stack = gtk::Stack::new();
        stack.set_vexpand(true);
        let gs = gtk::ScrolledWindow::new();
        gs.set_child(Some(&grid));
        let ls = gtk::ScrolledWindow::new();
        ls.set_child(Some(&list));
        stack.add_named(&gs, Some("grid"));
        stack.add_named(&ls, Some("list"));
        let ps = gtk::ScrolledWindow::new();
        let page = Page::new(&ps.vadjustment());
        // The page brings items into view itself. GTK would go back to the one in focus whenever
        // it's scrolled out of a tall group.
        let port = gtk::Viewport::new(None::<&gtk::Adjustment>, None::<&gtk::Adjustment>);
        port.set_scroll_to_focus(false);
        port.set_child(Some(&page));
        ps.set_child(Some(&port));
        stack.add_named(&ps, Some("groups"));
        let empty = gtk::Box::new(gtk::Orientation::Vertical, 8);
        empty.set_valign(gtk::Align::Center);
        empty.set_halign(gtk::Align::Center);
        empty.set_can_target(false);
        let et = kit::ui::sym("folder_open");
        et.add_css_class("empty-icon");
        empty.append(&et);
        let el = kit::ui::text("This folder is empty", "dim");
        el.set_halign(gtk::Align::Center);
        empty.append(&el);
        empty.set_visible(false);
        let over = gtk::Overlay::new();
        over.set_child(Some(&stack));
        over.add_overlay(&empty);
        let layer = crate::fx::Canvas::new();
        over.add_overlay(&layer);
        over.set_measure_overlay(&layer, false);
        over.set_clip_overlay(&layer, true);
        let editor = gtk::TextView::new();
        editor.add_css_class("inline-rename");
        editor.set_wrap_mode(gtk::WrapMode::WordChar);
        editor.set_accepts_tab(false);
        // In a frame whose margins set its size on every side (see `position_editor`) and that
        // asks for no room of its own: a long name wraps onto more lines instead of the field
        // growing past the item or taking the text view's own idea of its height.
        let editor_frame = gtk::ScrolledWindow::new();
        editor_frame.set_policy(gtk::PolicyType::Never, gtk::PolicyType::External);
        editor_frame.set_child(Some(&editor));
        editor_frame.set_visible(false);
        over.add_overlay(&editor_frame);
        over.set_measure_overlay(&editor_frame, false);
        over.set_clip_overlay(&editor_frame, true);
        let status = kit::ui::text("", "status");
        status.set_ellipsize(pango::EllipsizeMode::End);
        status.set_hexpand(true);
        status.set_xalign(0.0);
        // The icon size, in the grid's steps, at the right end of the status bar.
        let prefs = kit::prefs::read();
        kit::clock::follow_prefs(&prefs);
        let zoom = kit::prefs::number(&prefs, "files_zoom", 3.0).clamp(0.0, (SIZES.len() - 1) as f64) as usize;
        let list_zoom = kit::prefs::number(&prefs, "files_list_zoom", 1.0).clamp(0.0, (LIST_SIZES.len() - 1) as f64) as usize;
        let sizes = gtk::Scale::with_range(gtk::Orientation::Horizontal, 0.0, (SIZES.len() - 1) as f64, 1.0);
        sizes.set_draw_value(false);
        sizes.set_round_digits(0);
        sizes.set_value(zoom as f64);
        sizes.set_size_request(96, -1);
        sizes.set_valign(gtk::Align::Center);
        sizes.set_tooltip_text(Some("Icon size"));
        let step = |glyph: &str, tip: &str| {
            let b = gtk::Button::new();
            b.set_child(Some(&kit::ui::sym(glyph)));
            b.add_css_class("zoom-step");
            b.set_tooltip_text(Some(tip));
            b.set_valign(gtk::Align::Center);
            b
        };
        let (smaller, larger) = (step("remove", "Smaller icons"), step("add", "Larger icons"));
        let zoom_box = gtk::Box::new(gtk::Orientation::Horizontal, 2);
        zoom_box.append(&smaller);
        zoom_box.append(&sizes);
        zoom_box.append(&larger);
        let bar = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        bar.add_css_class("status-bar");
        bar.append(&status);
        bar.append(&zoom_box);
        let root = gtk::Box::new(gtk::Orientation::Vertical, 0);
        root.add_css_class("pane");
        let (center, strip) = (Center::new(&root, true), Center::new(&root, false));
        root.append(&strip.root);
        root.append(&center.root);
        root.append(&over);
        root.append(&bar);
        let p = Rc::new(Pane {
            root,
            center,
            strip,
            status_bar: bar,
            rename_generation: Cell::new(0),
            rename_layer: over,
            editor,
            editor_frame,
            renaming: RefCell::new(None),
            rename_label: RefCell::new(None),
            dir,
            filter,
            filtered,
            sorted,
            tree,
            sections,
            dates,
            grouper,
            page,
            anchor: Rc::default(),
            bringing: Rc::default(),
            sel,
            grid,
            list,
            columns: RefCell::new(Vec::new()),
            stack,
            empty,
            status,
            sizes,
            zoom_steps: (smaller, larger),
            location: RefCell::new(start.clone()),
            history: RefCell::new(Vec::new()),
            future: RefCell::new(Vec::new()),
            query,
            hidden,
            typed: RefCell::new((String::new(), Instant::now())),
            zoom_gen: Cell::new(0),
            zoom: Cell::new(zoom),
            list_zoom: Cell::new(list_zoom),
            view: Cell::new(View::Grid),
            found: gio::ListStore::new::<gio::FileInfo>(),
            hunt: RefCell::new(None),
            hunt_source: RefCell::new(None),
            hunt_debounce: RefCell::new(None),
            hunt_generation: Cell::new(0),
            search_cache: RefCell::new(None),
            cut: Rc::new(RefCell::new(Vec::new())),
            pending: RefCell::new(None),
            rename_new: RefCell::new(None),
            changing: Cell::new(false),
            top: Cell::new(false),
            dragging: RefCell::new(Vec::new()),
            layer,
            hush: Cell::new(false),
            gliding: Cell::new(false),
        });
        *told.borrow_mut() = Rc::downgrade(&p);
        let columns = p.build_columns();
        if let Some(cs) = p.list.sorter() {
            multi.append(cs.clone());
            inner.append(cs);
        }
        if let Some(c) = columns.first() {
            p.list.sort_by_column(Some(c), gtk::SortType::Ascending);
        }
        *p.columns.borrow_mut() = columns;
        p.grid.set_factory(Some(&p.grid_factory(None)));
        p.drag_from(p.grid.upcast_ref());
        p.drag_from(p.page.upcast_ref());
        p.drag_from(p.list.upcast_ref());
        p.wire();
        let v = match kit::prefs::text(&kit::prefs::read(), "files_view", "grid").as_str() {
            "list" => View::List,
            _ => View::Grid,
        };
        p.set_view(v);
        p.sync_center();
        if crate::downloads::is(start) {
            p.dir.set_file(None);
        }
        p
    }

    /// Shows the Download Center or the views, as the place is.
    fn sync_center(&self) {
        let (dir, own) = (self.location(), crate::downloads::is(&self.location()));
        self.rename_layer.set_visible(!own);
        self.status_bar.set_visible(!own);
        self.center.set_on(own);
        self.strip.set_on(groups::downloads(&dir));
    }

    fn weak(self: &Rc<Self>) -> Weak<Pane> {
        Rc::downgrade(self)
    }

    pub fn start_rename(self: &Rc<Self>, info: gio::FileInfo) {
        for pane in crate::panes() { pane.cancel_rename(); }
        let Some(file) = file_of(&info) else { return };
        let Some(pos) = (0..self.tree.n_items()).find(|&i| self.info_at(i).and_then(|i| file_of(&i)).is_some_and(|f| f.equal(&file))) else { return };
        // Reveal without a deferred row-focus request stealing the editor's focus.
        self.scroll_to(pos, gtk::ListScrollFlags::empty());
        self.editor.remove_css_class("error");
        self.editor.buffer().set_text(&info.display_name());
        *self.renaming.borrow_mut() = Some(info.clone());
        self.editor_frame.set_visible(true);
        self.position_editor();
        self.editor.grab_focus();
        let (a, b) = rename_selection(&info.display_name(), is_dir(&info));
        let buffer = self.editor.buffer();
        buffer.select_range(&buffer.iter_at_offset(a), &buffer.iter_at_offset(b));
        let me = self.weak();
        let generation = self.rename_generation.get();
        self.editor.add_tick_callback(move |_, _| {
            let Some(p) = me.upgrade() else { return glib::ControlFlow::Break };
            if p.rename_generation.get() != generation || p.renaming.borrow().is_none() { return glib::ControlFlow::Break; }
            p.position_editor();
            glib::ControlFlow::Continue
        });
    }

    fn cancel_rename(&self) {
        self.rename_generation.set(self.rename_generation.get().wrapping_add(1));
        self.renaming.borrow_mut().take();
        if let Some(label) = self.rename_label.borrow_mut().take().and_then(|w| w.upgrade()) { label.set_opacity(1.0); }
        self.editor_frame.set_visible(false);
    }

    fn commit_rename(&self) {
        let info = self.renaming.borrow().clone();
        let Some(info) = info else { return };
        if ops::rename(&info, self.editor_text().as_str()) {
            self.cancel_rename();
        } else {
            self.editor.add_css_class("error");
            self.editor.grab_focus();
        }
    }

    fn editor_text(&self) -> glib::GString {
        let buffer = self.editor.buffer();
        buffer.text(&buffer.start_iter(), &buffer.end_iter(), false)
    }

    fn position_editor(&self) {
        let Some(file) = self.renaming.borrow().as_ref().and_then(file_of) else { return };
        if let Some(label) = self.rename_label.borrow_mut().take().and_then(|w| w.upgrade()) { label.set_opacity(1.0); }
        let view = self.view_widget();
        self.editor_frame.set_opacity(0.0);
        self.editor_frame.set_can_target(false);
        for (pos, widget) in item_widgets(view) {
            let matches = self.info_at(pos).and_then(|i| file_of(&i)).is_some_and(|f| f.equal(&file));
            if !matches { continue; }
            let Some(label) = name_label(&widget) else { continue };
            let Some(bounds) = label.compute_bounds(&self.rename_layer) else { continue };
            let Some(scroll) = view.ancestor(gtk::ScrolledWindow::static_type()) else { continue };
            let Some(clip) = scroll.compute_bounds(&self.rename_layer) else { continue };
            // Keep the persistent editor focused offscreen, without painting over
            // adjacent rows or the status line. Recycling never owns its text.
            if bounds.y() < clip.y() || bounds.y() + bounds.height() > clip.y() + clip.height()
                || bounds.x() < clip.x() || bounds.x() + bounds.width() > clip.x() + clip.width() { break; }
            let grid = self.view.get() == View::Grid;
            if grid { self.editor.add_css_class("grid-name"); } else { self.editor.remove_css_class("grid-name"); }
            // The field grows with the name as it's typed, up to the item's room, so the text
            // stays put instead of scrolling inside a field the old name's width.
            let room = widget.compute_bounds(&self.rename_layer).unwrap_or(bounds);
            let typed = self.editor.create_pango_layout(Some(self.editor_text().as_str())).pixel_size().0 as f32 + 18.0;
            let (x, w) = if grid {
                let w = typed.max(bounds.width()).min(room.width());
                let x = bounds.x() + bounds.width() / 2.0 - w / 2.0;
                (x.clamp(room.x(), room.x() + room.width() - w), w)
            } else {
                (bounds.x(), typed.max(bounds.width()).min(room.x() + room.width() - bounds.x()))
            };
            // The field's every side is set by its margins: as wide as worked out above, and as
            // tall as the name takes there, wrapped onto as many lines as it needs.
            let (x, w) = (x.round().max(0.0) as i32, w.round() as i32);
            let layout = self.editor.create_pango_layout(Some(self.editor_text().as_str()));
            layout.set_width((w - 14).max(1) * pango::SCALE);
            layout.set_wrap(pango::WrapMode::WordChar);
            let top = bounds.y().round().max(0.0) as i32;
            let h = (layout.pixel_size().1 + 2).max(bounds.height().round() as i32);
            self.editor_frame.set_margin_start(x);
            self.editor_frame.set_margin_end((self.rename_layer.width() - x - w).max(0));
            self.editor_frame.set_margin_top(top);
            self.editor_frame.set_margin_bottom((self.rename_layer.height() - top - h).max(0));
            self.editor.set_justification(if grid { gtk::Justification::Center } else { gtk::Justification::Left });
            self.editor_frame.set_opacity(1.0);
            self.editor_frame.set_can_target(true);
            label.set_opacity(0.0);
            *self.rename_label.borrow_mut() = Some(label.downgrade());
            break;
        }
    }

    /// Where the first selected item's picture is, in `target`'s coordinates, while it shows in
    /// the view: for Quick Look to grow out of it and back into it.
    pub fn selected_spot(&self, target: &impl IsA<gtk::Widget>) -> Option<gtk::graphene::Rect> {
        if !self.root.is_mapped() { return None; }
        let first = self.selected_position()?;
        let view = self.view_widget();
        let scroll = view.ancestor(gtk::ScrolledWindow::static_type())?;
        let (_, widget) = item_widgets(view).into_iter().find(|(pos, _)| *pos == first)?;
        let image = item_image(&widget).filter(|i| i.is_mapped())?;
        // Only while it shows: scrolled out of the view, there's nothing to grow from.
        let seen = image.compute_bounds(&scroll)?;
        if seen.x() + seen.width() <= 0.0 || seen.y() + seen.height() <= 0.0 || seen.x() >= scroll.width() as f32 || seen.y() >= scroll.height() as f32 { return None; }
        image.compute_bounds(target)
    }

    /// Where the first selected item is in the view's order.
    pub fn selected_position(&self) -> Option<u32> {
        gtk::BitsetIter::init_first(&self.sel.selection()).map(|(_, first)| first)
    }

    pub fn trash_flights(&self, files: &[gio::File]) -> Vec<TrashFlight> {
        if !self.root.is_mapped() { return Vec::new(); }
        let Some(window) = self.root.root().and_downcast::<gtk::Window>() else { return Vec::new() };
        let view = self.view_widget();
        let mut out = Vec::new();
        for (pos, widget) in item_widgets(view) {
            let Some(info) = self.info_at(pos) else { continue };
            let Some(file) = file_of(&info) else { continue };
            if !files.iter().any(|f| f.equal(&file)) { continue; }
            let Some(image) = item_image(&widget) else { continue };
            let Some(scroll) = view.ancestor(gtk::ScrolledWindow::static_type()) else { continue };
            let center = gtk::graphene::Point::new(image.width() as f32 / 2.0, image.height() as f32 / 2.0);
            let Some(visible) = image.compute_point(&scroll, &center) else { continue };
            if !image.is_mapped() || visible.x() < 0.0 || visible.y() < 0.0 || visible.x() >= scroll.width() as f32 || visible.y() >= scroll.height() as f32 { continue; }
            let Some(point) = image.compute_point(&window, &center) else { continue };
            // Folders show Digit's own folder art; tell the shell which one so it flies as drawn.
            let icon = if info.file_type() == gio::FileType::Directory {
                format!("digit-folder:{}", kit::folder::glyph(&file))
            } else {
                let icon = thumbs::icon(&image).or_else(|| image.gicon()).unwrap_or_else(|| icon_for(&info));
                let Some(icon) = icon.to_string() else { continue };
                icon.to_string()
            };
            out.push(TrashFlight { uri: file.uri().to_string(), x: point.x(), y: point.y(), size: image.pixel_size().max(1), icon });
            if out.len() == 3 { break; }
        }
        out
    }

    /// Makes the items of `grid`, or of the grid of one group.
    fn grid_factory(self: &Rc<Self>, slice: Option<&Slice>) -> gtk::SignalListItemFactory {
        let f = gtk::SignalListItemFactory::new();
        let me = self.weak();
        let slice = slice.map(|s| s.downgrade());
        f.connect_setup(move |_, o| {
            let Some(item) = o.downcast_ref::<gtk::ListItem>() else { return };
            if let Some(slice) = &slice {
                kit::tag::set(item, "digit-slice", slice.clone());
            }
            let b = gtk::Box::new(gtk::Orientation::Vertical, 3);
            b.add_css_class("cell");
            b.set_valign(gtk::Align::Start);
            let frame = gtk::Box::new(gtk::Orientation::Vertical, 0);
            frame.add_css_class("thumbbox");
            frame.set_halign(gtk::Align::Center);
            let img = gtk::Image::new();
            img.add_css_class("thumb");
            img.set_halign(gtk::Align::Center);
            img.set_valign(gtk::Align::Center);
            img.set_vexpand(true);
            frame.append(&img);
            let l = gtk::Label::new(None);
            l.add_css_class("fname");
            l.set_halign(gtk::Align::Center);
            l.set_wrap(true);
            l.set_wrap_mode(pango::WrapMode::WordChar);
            l.set_lines(2);
            l.set_ellipsize(pango::EllipsizeMode::End);
            l.set_justify(gtk::Justification::Center);
            l.set_max_width_chars(16);
            l.set_width_chars(10);
            b.append(&frame);
            b.append(&l);
            item.set_child(Some(&b));
            if let Some(p) = me.upgrade() {
                p.attach(&b, item.clone().upcast::<glib::Object>().downgrade());
            }
        });
        let me = self.weak();
        f.connect_bind(move |_, o| {
            let Some(item) = o.downcast_ref::<gtk::ListItem>() else { return };
            let (Some(b), Some(info)) = (item.child(), row_info(item.item())) else { return };
            let Some(frame) = b.first_child() else { return };
            let Some(img) = frame.first_child().and_downcast::<gtk::Image>() else { return };
            let Some(l) = b.last_child().and_downcast::<gtk::Label>() else { return };
            let px = me.upgrade().map(|p| SIZES[p.zoom.get()]).unwrap_or(72);
            let room = square(px);
            frame.set_size_request(room, room);
            match is_dir(&info).then(|| target_of(&info)).flatten() {
                Some(dir) => crate::art::set_low(&img, &dir, px),
                None => {
                    img.set_pixel_size(px);
                    img.set_from_gicon(&icon_for(&info));
                }
            }
            l.set_text(&info.display_name());
            let opacity = me.upgrade().map_or(1.0, |p| p.item_opacity(&info));
            b.set_opacity(opacity);
            if px >= 56 {
                thumbs::load(&img, &info, px);
            }
        });
        f.connect_unbind(|_, o| {
            if let Some(img) = o.downcast_ref::<gtk::ListItem>().and_then(|i| i.child()).and_then(|b| b.first_child()).and_then(|f| f.first_child()).and_downcast::<gtk::Image>() {
                thumbs::forget(&img);
            }
        });
        f
    }

    fn build_columns(self: &Rc<Self>) -> Vec<gtk::ColumnViewColumn> {
        let mut out = Vec::new();
        let specs: [(&str, i32); 4] = [("Name", 0), ("Size", 1), ("Modified", 2), ("Kind", 3)];
        for (title, which) in specs {
            let f = gtk::SignalListItemFactory::new();
            let me = self.weak();
            f.connect_setup(move |_, o| {
                let Some(cell) = o.downcast_ref::<gtk::ColumnViewCell>() else { return };
                let b = gtk::Box::new(gtk::Orientation::Horizontal, 10);
                if which == 0 {
                    b.add_css_class("namecell");
                    let img = gtk::Image::new();
                    img.set_pixel_size(22);
                    b.append(&img);
                }
                let l = gtk::Label::new(None);
                l.set_xalign(0.0);
                l.set_ellipsize(pango::EllipsizeMode::End);
                if which != 0 {
                    l.add_css_class("dim");
                }
                if which == 1 {
                    l.add_css_class("mono");
                }
                b.append(&l);
                if which != 0 {
                    cell.set_child(Some(&b));
                    return;
                }
                let expander = gtk::TreeExpander::new();
                expander.set_indent_for_icon(true);
                expander.set_child(Some(&b));
                cell.set_child(Some(&expander));
                if let Some(p) = me.upgrade() {
                    p.attach(&b, cell.clone().upcast::<glib::Object>().downgrade());
                }
            });
            let me = self.weak();
            f.connect_bind(move |_, o| {
                let Some(cell) = o.downcast_ref::<gtk::ColumnViewCell>() else { return };
                let (Some(b), Some(info)) = (cell.child(), row_info(cell.item())) else { return };
                let b = match b.downcast::<gtk::TreeExpander>() {
                    Ok(expander) => {
                        expander.set_list_row(cell.item().and_downcast::<gtk::TreeListRow>().as_ref());
                        let Some(b) = expander.child() else { return };
                        b
                    }
                    Err(b) => b,
                };
                let Some(l) = b.last_child().and_downcast::<gtk::Label>() else { return };
                match which {
                    0 => {
                        if let Some(img) = b.first_child().and_downcast::<gtk::Image>() {
                            let px = me.upgrade().map_or(22, |p| LIST_SIZES[p.list_zoom.get()]);
                            match is_dir(&info).then(|| target_of(&info)).flatten() {
                                Some(dir) => crate::art::set(&img, &dir, px),
                                None => {
                                    img.set_from_gicon(&icon_for(&info));
                                    img.set_pixel_size(px);
                                }
                            }
                        }
                        l.set_text(&info.display_name());
                        let opacity = me.upgrade().map_or(1.0, |p| p.item_opacity(&info));
                        b.set_opacity(opacity);
                    }
                    1 => l.set_text(&if is_dir(&info) { "—".to_string() } else { size_text(info.size().max(0) as u64) }),
                    2 => l.set_text(&info.modification_date_time().map(|d| when(&d)).unwrap_or_default()),
                    _ => l.set_text(&kind(&info)),
                }
            });
            let col = gtk::ColumnViewColumn::new(Some(title), Some(f));
            col.set_resizable(true);
            match which {
                0 => {
                    col.set_expand(true);
                    col.set_sorter(Some(&sorter(|a, b| order(key(a), key(b)))));
                }
                1 => {
                    col.set_fixed_width(110);
                    col.set_sorter(Some(&sorter(|a, b| order(a.size(), b.size()))));
                }
                2 => {
                    col.set_fixed_width(170);
                    col.set_sorter(Some(&sorter(|a, b| order(modified(a), modified(b)))));
                }
                _ => {
                    col.set_fixed_width(190);
                    col.set_sorter(Some(&sorter(|a, b| order(kind(a), kind(b)))));
                }
            }
            self.list.append_column(&col);
            out.push(col);
        }
        out
    }

    fn item_at(view: &gtk::Widget, x: f64, y: f64) -> Option<u32> {
        fn tagged(w: &gtk::Widget) -> Option<u32> {
            let item = kit::tag::get::<glib::WeakRef<glib::Object>>(w, "digit-item")?;
            position(&item)
        }
        fn search(w: &gtk::Widget, depth: u32) -> Option<u32> {
            if let Some(pos) = tagged(w) {
                return Some(pos);
            }
            if depth > 6 {
                return None;
            }
            let mut c = w.first_child();
            while let Some(child) = c {
                if let Some(pos) = search(&child, depth + 1) {
                    return Some(pos);
                }
                c = child.next_sibling();
            }
            None
        }
        let mut cur = view.pick(x, y, gtk::PickFlags::DEFAULT);
        while let Some(w) = cur {
            if &w == view {
                return None;
            }
            if let Some(pos) = tagged(&w) {
                return Some(pos);
            }
            if matches!(w.css_name().as_str(), "child" | "row") && w.parent().is_some_and(|p| matches!(p.css_name().as_str(), "gridview" | "listview")) {
                return search(&w, 0);
            }
            cur = w.parent();
        }
        None
    }

    fn drag_from(self: &Rc<Self>, view: &gtk::Widget) {
        let held = gtk::GestureDrag::new();
        held.set_button(gdk::BUTTON_PRIMARY);
        held.set_propagation_phase(gtk::PropagationPhase::Capture);
        let on_item = Rc::new(std::cell::Cell::new(false));
        let v = view.clone();
        let flag = on_item.clone();
        held.connect_drag_begin(move |_, x, y| flag.set(Pane::item_at(&v, x, y).is_some()));
        let v = view.clone();
        let flag = on_item.clone();
        held.connect_drag_update(move |g, _, _| {
            if !flag.replace(false) {
                return;
            }
            let mut hosts = vec![v.clone()];
            let mut c = v.first_child();
            while let Some(w) = c {
                if w.css_name() == "listview" {
                    hosts.push(w.clone());
                }
                c = w.next_sibling();
            }
            for host in hosts {
                let controllers = host.observe_controllers();
                for i in 0..controllers.n_items() {
                    if let Some(rubber) = controllers.item(i).and_downcast::<gtk::GestureDrag>() {
                        if rubber != *g {
                            rubber.set_state(gtk::EventSequenceState::Denied);
                        }
                    }
                }
            }
        });
        view.add_controller(held);
        let drag = gtk::DragSource::new();
        drag.set_propagation_phase(gtk::PropagationPhase::Capture);
        drag.set_actions(gdk::DragAction::COPY | gdk::DragAction::MOVE | gdk::DragAction::LINK);
        let prepared = Rc::new(Cell::new(None));
        let preview = prepared.clone();
        let me = self.weak();
        let v = view.clone();
        drag.connect_prepare(move |_, x, y| {
            let p = me.upgrade()?;
            let pos = Pane::item_at(&v, x, y)?;
            if !p.sel.is_selected(pos) {
                p.sel.select_item(pos, true);
            }
            let files = p.selected_files();
            if files.is_empty() {
                return None;
            }
            // Freeze artwork and text at desktop size before dimming the source.
            preview.set(Some(p.drag_preview(&v, pos, (x, y))?));
            Some(gdk::ContentProvider::for_value(&gdk::FileList::from_array(&files).to_value()))
        });
        let me = self.weak();
        drag.connect_drag_begin(move |_, system| {
            let Some(p) = me.upgrade() else { return };
            if let Some((preview, hot)) = prepared.take() {
                let _ = kit::drag::set_icon(system, &preview, hot);
            }
            let selected = p.selected();
            *p.dragging.borrow_mut() = selected;
            p.sync_drag_opacity();
        });
        let me = self.weak();
        drag.connect_drag_end(move |_, _, _| {
            let Some(p) = me.upgrade() else { return };
            p.dragging.borrow_mut().clear();
            p.sync_drag_opacity();
        });
        view.add_controller(drag);
    }

    fn item_opacity(&self, info: &gio::FileInfo) -> f64 {
        let uri = file_of(info).map(|f| f.uri().to_string());
        let cut = uri.is_some_and(|uri| self.cut.borrow().contains(&uri));
        let lifted = self.dragging.borrow().contains(info);
        let base = if info.is_hidden() || cut { 0.55 } else { 1.0 };
        base * if lifted { 0.4 } else { 1.0 }
    }

    fn sync_drag_opacity(&self) {
        for view in [self.grid.upcast_ref(), self.page.upcast_ref(), self.list.upcast_ref()] {
            for (pos, widget) in item_widgets(view) {
                if let Some(info) = self.info_at(pos) {
                    let opacity = self.item_opacity(&info);
                    widget.set_opacity(opacity);
                }
            }
        }
    }

    fn drag_preview(&self, view: &gtk::Widget, anchor: u32, pointer: (f64, f64)) -> Option<(gdk::Paintable, (i32, i32))> {
        let widgets = item_widgets(view);
        let (_, front) = widgets.iter().find(|(pos, _)| *pos == anchor)?;
        let image = item_image(front)?;
        let bounds = image.compute_bounds(view)?;
        let px = image.pixel_size().max(1) as f64;
        let name = front.last_child()?.compute_bounds(view)?;
        let mut entries = vec![(anchor, front.clone())];
        entries.extend(widgets.iter().filter(|(pos, w)| *pos != anchor && self.sel.is_selected(*pos) && w.is_mapped()).take(2).cloned());
        let theme = gtk::IconTheme::for_display(&view.display());
        let mut cards = Vec::new();
        for (pos, widget) in entries {
            let info = self.info_at(pos)?;
            let image = item_image(&widget)?;
            // Reuse loaded thumbnails. Request folders and themed icons at 64 px
            // as list artwork may only have been loaded at 22 px.
            let folder = is_dir(&info).then(|| target_of(&info)).flatten();
            let icon = folder.as_ref()
                .and_then(|f| crate::art::folder(kit::folder::glyph(f), DRAG_ICON as i32 * view.scale_factor()))
                .map(|t| t.upcast::<gdk::Paintable>())
                .or_else(|| folder.is_none().then(|| image.paintable()).flatten())
                .unwrap_or_else(|| theme.lookup_by_gicon(&icon_for(&info), DRAG_ICON as i32,
                    view.scale_factor(), view.direction(), gtk::IconLookupFlags::empty()).upcast());
            let label = view.create_pango_layout(Some(&info.display_name()));
            let mut font = view.pango_context().font_description().unwrap_or_default();
            font.set_absolute_size(13.0 * pango::SCALE as f64);
            font.set_weight(pango::Weight::Medium);
            font.set_variations(Some("wght=520"));
            label.set_font_description(Some(&font));
            label.set_width((DRAG_CELL.0 as i32 - 12) * pango::SCALE);
            label.set_height(-2);
            label.set_wrap(pango::WrapMode::WordChar);
            label.set_ellipsize(pango::EllipsizeMode::End);
            label.set_alignment(pango::Alignment::Center);
            cards.push((icon.current_image(), label));
        }
        let aspect = cards[0].0.intrinsic_aspect_ratio();
        let (w, h) = artwork_size(aspect, px);
        let artwork = (bounds.x() as f64 + (bounds.width() as f64 - w) / 2.0,
                       bounds.y() as f64 + (bounds.height() as f64 - h) / 2.0, w, h);
        let target = preview_regions(artwork_size(aspect, DRAG_ICON), cards[0].1.pixel_size().1 as f64);
        let grab = preview_grab(pointer, [artwork, (name.x() as f64, name.y() as f64,
            name.width() as f64, name.height() as f64)], target);
        let count = self.sel.selection().size();
        let sizes = vec![DRAG_CELL; cards.len()];
        let badge = (count > 1).then(|| {
            let layout = view.create_pango_layout(Some(&count.to_string()));
            layout.set_font_description(Some(&pango::FontDescription::from_string("Readex Pro Medium 10")));
            layout
        });
        let badge_size = badge.as_ref().map(|l| {
            let (w, h) = l.pixel_size();
            ((w + 12) as f64, (h + 6) as f64)
        });
        let geometry = drag_geometry(&sizes, grab, badge_size, view.scale_factor());
        let snapshot = gtk::Snapshot::new();
        // Resolve the same installed selection colors as the source cells.
        #[allow(deprecated)]
        let color = |name| view.style_context().lookup_color(name).unwrap_or_else(|| view.color());
        let bg = color("accent_bg_color");
        let fg = color("accent_fg_color");
        let round = kit::style::look().round;
        // GDK hotspots use logical, integer coordinates, even on scaled outputs.
        // Compensate the fractional grab in the contents, rather than rounding it
        // away. GTK/GDK scales the vector snapshot and its loaded textures.
        snapshot.translate(&gtk::graphene::Point::new(geometry.shift.0 as f32, geometry.shift.1 as f32));
        for (i, (icon, label)) in cards.iter().enumerate().rev() {
            let offset = stack_offset(i);
            snapshot.save();
            snapshot.translate(&gtk::graphene::Point::new(offset as f32, offset as f32));
            // The artwork and name keep their own sizes; never scale a whole
            // grid cell or a wide list row into the drag surface.
            snapshot.save();
            let (w, h) = artwork_size(icon.intrinsic_aspect_ratio(), DRAG_ICON);
            let art = preview_regions((w, h), 0.0)[0];
            snapshot.translate(&gtk::graphene::Point::new(art.0 as f32, art.1 as f32));
            icon.snapshot(&snapshot, w, h);
            snapshot.restore();
            let (_, text) = label.pixel_extents();
            let rect = gtk::graphene::Rect::new(text.x() as f32, DRAG_NAME_Y as f32 - 1.0,
                text.width() as f32 + 12.0, text.height() as f32 + 2.0);
            snapshot.push_rounded_clip(&gtk::gsk::RoundedRect::from_rect(rect, (6.0 * round) as f32));
            snapshot.append_color(&bg, &rect);
            snapshot.pop();
            snapshot.translate(&gtk::graphene::Point::new(6.0, DRAG_NAME_Y as f32));
            snapshot.append_layout(label, &fg);
            snapshot.restore();
        }
        if let (Some(layout), Some((w, h))) = (badge, badge_size) {
            let rect = gtk::graphene::Rect::new((sizes[0].0 - w) as f32, 0.0, w as f32, h as f32);
            snapshot.push_rounded_clip(&gtk::gsk::RoundedRect::from_rect(rect, h as f32 / 2.0));
            snapshot.append_color(&bg, &rect);
            snapshot.pop();
            snapshot.translate(&gtk::graphene::Point::new(rect.x() + 6.0, 3.0));
            snapshot.append_layout(&layout, &fg);
        }
        snapshot.to_paintable(Some(&gtk::graphene::Size::new(geometry.size.0 as f32, geometry.size.1 as f32)))
            .map(|image| (image, geometry.hotspot))
    }

    /// The file at `pos` was clicked with another button than the first: its menu, or a new tab.
    fn pressed(self: &Rc<Self>, g: &gtk::GestureClick, pos: u32, n: i32, x: f64, y: f64) {
        let button = g.current_button();
        if button == 3 {
            g.set_state(gtk::EventSequenceState::Claimed);
            if !self.sel.is_selected(pos) {
                self.sel.select_item(pos, true);
            }
            if let Some(w) = g.widget() {
                let (px, py) = w.compute_point(&self.root, &gtk::graphene::Point::new(x as f32, y as f32)).map(|pt| (pt.x() as f64, pt.y() as f64)).unwrap_or((x, y));
                crate::menu(self, Some((px, py)), true);
            }
        } else if button == 2 && n == 1 {
            g.set_state(gtk::EventSequenceState::Claimed);
            if let Some(f) = self.info_at(pos).filter(is_dir).and_then(|i| target_of(&i)) {
                crate::new_tab(&f);
            }
        }
    }

    fn attach(self: &Rc<Self>, w: &gtk::Box, item: glib::WeakRef<glib::Object>) {
        let click = gtk::GestureClick::new();
        click.set_button(0);
        let me = self.weak();
        let it = item.clone();
        click.connect_pressed(move |g, n, x, y| {
            let Some(p) = me.upgrade() else { return };
            let Some(pos) = position(&it) else { return };
            p.pressed(g, pos, n, x, y);
        });
        w.add_controller(click);
        kit::tag::set(w, "digit-item", item.clone());
        let me = self.weak();
        let it = item.clone();
        w.add_controller(crate::ark::target(move || {
            let p = me.upgrade()?;
            position(&it).and_then(|pos| p.info_at(pos)).filter(is_dir).and_then(|i| target_of(&i))
        }));
        let drop = gtk::DropTarget::new(gdk::FileList::static_type(), gdk::DragAction::COPY | gdk::DragAction::MOVE);
        let me = self.weak();
        let it = item.clone();
        drop.connect_accept(move |_, _| {
            let Some(p) = me.upgrade() else { return false };
            position(&it).and_then(|pos| p.info_at(pos)).is_some_and(|i| is_dir(&i))
        });
        let me = self.weak();
        drop.connect_drop(move |t, value, _, _| {
            let Some(p) = me.upgrade() else { return false };
            let Ok(list) = value.get::<gdk::FileList>() else { return false };
            let Some(dest) = position(&item).and_then(|pos| p.info_at(pos)).filter(is_dir).and_then(|i| target_of(&i)) else { return false };
            let files: Vec<gio::File> = list.files().into_iter().filter(|f| !f.equal(&dest)).collect();
            if files.is_empty() {
                return false;
            }
            ops::dropped(files, &dest, t.current_event_state().contains(gdk::ModifierType::CONTROL_MASK));
            true
        });
        w.add_controller(drop);
    }

    fn wire(self: &Rc<Self>) {
        let me = self.weak();
        self.sizes.connect_value_changed(move |s| {
            if let Some(p) = me.upgrade() { p.zoom_to(s.value().round().max(0.0) as usize); }
        });
        for (button, d) in [(&self.zoom_steps.0, -1), (&self.zoom_steps.1, 1)] {
            let me = self.weak();
            button.connect_clicked(move |_| {
                if let Some(p) = me.upgrade() { p.zoom_by(d); }
            });
        }
        let me = self.weak();
        let ed = self.editor.downgrade();
        self.editor.buffer().connect_changed(move |buffer| {
            // A name is one line: what's pasted across lines joins up.
            let text = buffer.text(&buffer.start_iter(), &buffer.end_iter(), false);
            if text.contains(['\n', '\r']) {
                buffer.set_text(&text.replace(['\n', '\r'], ""));
            }
            if let Some(ed) = ed.upgrade() { ed.remove_css_class("error"); }
        });
        // Enter is known by the line break it types, not by its key: an input method (Chinese,
        // Japanese, Korean) takes Enter first to confirm what's being composed, and only a
        // plain Enter reaches the text as a break.
        let enter = me.clone();
        self.editor.buffer().connect_insert_text(move |buffer, _, text| {
            if matches!(text, "\n" | "\r" | "\r\n") {
                buffer.stop_signal_emission_by_name("insert-text");
                let me = enter.clone();
                glib::idle_add_local_once(move || {
                    if let Some(p) = me.upgrade() { p.commit_rename(); }
                });
            }
        });
        // Escape after the text and its input method had their turn: while composing, it
        // drops what's composed first.
        let keys = gtk::EventControllerKey::new();
        keys.connect_key_pressed(move |_, key, _, _| {
            if key != gdk::Key::Escape {
                return glib::Propagation::Proceed;
            }
            if let Some(p) = me.upgrade() { p.cancel_rename(); }
            glib::Propagation::Stop
        });
        self.editor.add_controller(keys);
        let focus = gtk::EventControllerFocus::new();
        let me = self.weak();
        focus.connect_leave(move |_| {
            let Some(p) = me.upgrade() else { return };
            let generation = p.rename_generation.get();
            let me = me.clone();
            glib::idle_add_local_once(move || {
                if let Some(p) = me.upgrade() && p.rename_generation.get() == generation { p.commit_rename(); }
            });
        });
        self.editor.add_controller(focus);
        let me = self.weak();
        self.sorted.connect_items_changed(move |_, _, _, _| {
            let me = me.clone();
            glib::idle_add_local_once(move || {
                let Some(p) = me.upgrade() else { return };
                let file = p.renaming.borrow().as_ref().and_then(file_of);
                let generation = p.rename_generation.get();
                if let Some(file) = file {
                    glib::spawn_future_local(async move {
                        if let Err(e) = file.query_info_future("standard::name", gio::FileQueryInfoFlags::NOFOLLOW_SYMLINKS, glib::Priority::DEFAULT).await {
                            if e.matches(gio::IOErrorEnum::NotFound) && p.rename_generation.get() == generation && p.renaming.borrow().as_ref().and_then(file_of).is_some_and(|f| f.equal(&file)) { p.cancel_rename(); }
                        }
                    });
                }
            });
        });
        let me = self.weak();
        self.grid.connect_activate(move |_, pos| {
            if let Some(p) = me.upgrade() {
                p.activate(pos);
            }
        });
        let me = self.weak();
        self.list.connect_activate(move |_, pos| {
            if let Some(p) = me.upgrade() {
                p.activate(pos);
            }
        });
        let me = self.weak();
        self.sel.connect_items_changed(move |_, _, _, _| {
            if let Some(p) = me.upgrade().filter(|p| p.paged()) {
                p.page.follow(&p.sections.spans());
            }
        });
        // As the folder opened takes the place of the one before, which kept its own groups.
        let me = self.weak();
        self.dir.connect_entering(move || {
            if let Some(p) = me.upgrade() {
                p.regroup(p.grouping());
            }
        });
        // Past midnight today's files are yesterday's.
        let me = self.weak();
        glib::timeout_add_seconds_local(60, move || {
            let Some(p) = me.upgrade() else { return glib::ControlFlow::Break };
            if p.dates.today() && p.dates.by().is_some() {
                p.reorder();
            }
            glib::ControlFlow::Continue
        });
        self.wire_page();
        // Incremental filtering/sorting can settle after DirectoryList finishes.
        // Keep a pending reveal until both models have processed the directory.
        let me = self.weak();
        self.dir.connect_loading_notify(move || {
            if let Some(p) = me.upgrade() {
                p.after_change();
            }
        });
        let me = self.weak();
        self.sorted.connect_items_changed(move |_, _, _, _| {
            if let Some(p) = me.upgrade() {
                p.after_change();
            }
        });
        let me = self.weak();
        self.filtered.connect_pending_notify(move |_| {
            if let Some(p) = me.upgrade() {
                p.after_change();
            }
        });
        let me = self.weak();
        self.sorted.connect_pending_notify(move |_| {
            if let Some(p) = me.upgrade() {
                p.after_change();
            }
        });
        // Scrolled while a folder is still read: it stays where it was taken.
        for view in [self.grid.upcast_ref::<gtk::Widget>(), self.page.upcast_ref(), self.list.upcast_ref()] {
            let wheel = gtk::EventControllerScroll::new(gtk::EventControllerScrollFlags::VERTICAL);
            wheel.set_propagation_phase(gtk::PropagationPhase::Capture);
            let me = self.weak();
            wheel.connect_scroll(move |_, _, _| {
                if let Some(p) = me.upgrade() {
                    p.top.set(false);
                }
                glib::Propagation::Proceed
            });
            view.add_controller(wheel);
        }
        let me = self.weak();
        self.sel.connect_selection_changed(move |_, _, _| {
            if let Some(p) = me.upgrade() {
                p.sync_status();
                crate::selection_changed(&p);
            }
        });
        // In split view the side under the pointer becomes the one being worked in.
        let hover = gtk::EventControllerMotion::new();
        let me = self.weak();
        hover.connect_enter(move |c, _, _| {
            let Some(p) = me.upgrade() else { return };
            crate::focus_pane(&p);
            // Take keyboard focus too, unless something is being typed into.
            let typing = c.widget().and_then(|w| w.root()).and_then(|r| r.focus()).is_some_and(|f| f.is::<gtk::Text>() || f.ancestor(gtk::Text::static_type()).is_some());
            if !typing {
                p.focus();
            }
        });
        self.root.add_controller(hover);
        for w in [self.grid.clone().upcast::<gtk::Widget>(), self.page.clone().upcast(), self.list.clone().upcast::<gtk::Widget>()] {
            let click = gtk::GestureClick::new();
            click.set_button(0);
            let me = self.weak();
            click.connect_pressed(move |g, n, x, y| {
                let Some(p) = me.upgrade() else { return };
                crate::focus_pane(&p);
                // A row is its file's all along, not only where the name is.
                let on = g.widget().and_then(|w| Pane::item_at(&w, x, y));
                match g.current_button() {
                    2 | 3 if let Some(pos) = on => p.pressed(g, pos, n, x, y),
                    3 => {
                        p.sel.unselect_all();
                        let (px, py) = g.widget().and_then(|w| w.compute_point(&p.root, &gtk::graphene::Point::new(x as f32, y as f32))).map(|pt| (pt.x() as f64, pt.y() as f64)).unwrap_or((x, y));
                        crate::menu(&p, Some((px, py)), false);
                    }
                    1 => {
                        let held = g.current_event_state().intersects(gdk::ModifierType::CONTROL_MASK | gdk::ModifierType::SHIFT_MASK);
                        if !held && on.is_none() {
                            p.sel.unselect_all();
                        }
                    }
                    8 => p.back(),
                    9 => p.forward(),
                    _ => {}
                }
            });
            w.add_controller(click);
            let keys = gtk::EventControllerKey::new();
            let me = self.weak();
            keys.connect_key_pressed(move |_, key, _, mods| {
                let Some(p) = me.upgrade() else { return glib::Propagation::Proceed };
                if p.key(key, mods) { glib::Propagation::Stop } else { glib::Propagation::Proceed }
            });
            w.add_controller(keys);
            let look = gtk::EventControllerKey::new();
            look.set_propagation_phase(gtk::PropagationPhase::Capture);
            let me = self.weak();
            look.connect_key_pressed(move |_, key, _, mods| {
                let Some(p) = me.upgrade() else { return glib::Propagation::Proceed };
                if p.renaming.borrow().is_some() { return glib::Propagation::Proceed; }
                let plain = !mods.intersects(gdk::ModifierType::CONTROL_MASK | gdk::ModifierType::ALT_MASK | gdk::ModifierType::SHIFT_MASK);
                if key == gdk::Key::space && plain && p.typed.borrow().0.is_empty() {
                    crate::look::toggle();
                    return glib::Propagation::Stop;
                }
                glib::Propagation::Proceed
            });
            w.add_controller(look);
            let drop = gtk::DropTarget::new(gdk::FileList::static_type(), gdk::DragAction::COPY | gdk::DragAction::MOVE);
            let me = self.weak();
            drop.connect_drop(move |t, value, _, _| {
                let Some(p) = me.upgrade() else { return false };
                let Ok(list) = value.get::<gdk::FileList>() else { return false };
                let dest = p.location();
                let files: Vec<gio::File> = list.files().into_iter().filter(|f| f.parent().is_none_or(|d| !d.equal(&dest))).collect();
                if files.is_empty() {
                    return false;
                }
                ops::dropped(files, &dest, t.current_event_state().contains(gdk::ModifierType::CONTROL_MASK));
                true
            });
            w.add_controller(drop);
            let me = self.weak();
            w.add_controller(crate::ark::target(move || me.upgrade().map(|p| p.location()).filter(|d| d.is_native())));
            let wheel = gtk::EventControllerScroll::new(gtk::EventControllerScrollFlags::VERTICAL);
            wheel.set_propagation_phase(gtk::PropagationPhase::Capture);
            let me = self.weak();
            wheel.connect_scroll(move |c, _, dy| {
                let Some(p) = me.upgrade() else { return glib::Propagation::Proceed };
                if !c.current_event_state().contains(gdk::ModifierType::CONTROL_MASK) {
                    return glib::Propagation::Proceed;
                }
                p.zoom_by(if dy < 0.0 { 1 } else { -1 });
                glib::Propagation::Stop
            });
            w.add_controller(wheel);
            let focus = gtk::EventControllerFocus::new();
            let me = self.weak();
            focus.connect_enter(move |_| {
                if let Some(p) = me.upgrade() {
                    crate::focus_pane(&p);
                }
            });
            w.add_controller(focus);
        }
    }

    fn key(self: &Rc<Self>, key: gdk::Key, mods: gdk::ModifierType) -> bool {
        if self.renaming.borrow().is_some() { return false; }
        let ctrl = mods.contains(gdk::ModifierType::CONTROL_MASK);
        let alt = mods.contains(gdk::ModifierType::ALT_MASK);
        match key {
            gdk::Key::BackSpace if !ctrl => {
                if !self.typed.borrow().0.is_empty() && self.typed.borrow().1.elapsed() < Duration::from_millis(1200) {
                    let mut t = self.typed.borrow_mut();
                    t.0.pop();
                    t.1 = Instant::now();
                    return true;
                }
                self.up();
                true
            }
            gdk::Key::space if !ctrl && !alt && self.typed.borrow().0.is_empty() => {
                crate::look::toggle();
                true
            }
            gdk::Key::Menu => {
                crate::menu(self, None, self.sel.selection().size() > 0);
                true
            }
            _ => {
                if ctrl || alt {
                    return false;
                }
                let Some(c) = key.to_unicode().filter(|c| !c.is_control()) else { return false };
                if c == ' ' && self.typed.borrow().0.is_empty() {
                    return false;
                }
                let prefix = {
                    let mut t = self.typed.borrow_mut();
                    if t.1.elapsed() > Duration::from_millis(1200) {
                        t.0.clear();
                    }
                    t.0.extend(c.to_lowercase());
                    t.1 = Instant::now();
                    t.0.clone()
                };
                self.jump(&prefix);
                true
            }
        }
    }

    fn jump(&self, prefix: &str) {
        let hit = self.find_top(|f| f.display_name().to_lowercase().starts_with(prefix));
        let hit = hit.or_else(|| self.find_top(|f| f.display_name().to_lowercase().contains(prefix)));
        if let Some(pos) = hit {
            self.reveal(pos);
        }
    }

    pub fn reveal(&self, pos: u32) {
        self.scroll_to(pos, gtk::ListScrollFlags::FOCUS | gtk::ListScrollFlags::SELECT);
    }

    fn scroll_to(&self, pos: u32, flags: gtk::ListScrollFlags) {
        match self.view.get() {
            View::Grid if self.paged() => self.bring(pos, flags),
            View::Grid => self.grid.scroll_to(pos, flags, None),
            View::List => self.list.scroll_to(pos, None::<&gtk::ColumnViewColumn>, flags, None),
        }
    }

    fn to_top(&self) {
        self.scroll_to(0, gtk::ListScrollFlags::empty());
        if self.view.get() == View::List && self.list.header_factory().is_some() {
            // GTK puts the first file at the top, its group's title just above the view.
            let frames = Cell::new(0);
            self.list.add_tick_callback(move |list, _| {
                if let Some(v) = list.vadjustment() {
                    v.set_value(0.0);
                }
                frames.set(frames.get() + 1);
                if frames.get() < 3 { glib::ControlFlow::Continue } else { glib::ControlFlow::Break }
            });
        }
    }

    /// Scrolls the page of groups to `pos`. Its grids can't: they don't scroll themselves.
    fn bring(&self, pos: u32, flags: gtk::ListScrollFlags) {
        if self.page.grid_at(pos).is_none() {
            // The first of a new group, whose grid is made in a moment: shown then.
            if flags.contains(gtk::ListScrollFlags::SELECT) {
                *self.pending.borrow_mut() = self.info_at(pos).and_then(|i| i.name().to_str().map(str::to_string));
            }
            return;
        }
        if flags.contains(gtk::ListScrollFlags::SELECT) {
            self.anchor.set(pos);
            self.sel.select_item(pos, true);
        }
        let focus = flags.contains(gtk::ListScrollFlags::FOCUS);
        let found = move |page: &Page| {
            if !page.placed() {
                return false;
            }
            let Some((_, w)) = item_widgets(page.upcast_ref()).into_iter().find(|(p, w)| *p == pos && w.is_mapped() && w.width() > 0) else { return false };
            page.show(&w);
            if focus && let Some(child) = w.parent() {
                child.grab_focus();
            }
            true
        };
        // A newer one takes over from one still on its way.
        let turn = self.bringing.get().0 + 1;
        self.bringing.set((turn, false));
        if found(&self.page) {
            return;
        }
        self.bringing.set((turn, true));
        // Too far down for its grid to have made it, or not laid out yet: near it first, then to
        // it once it's there.
        if self.page.placed() {
            self.page.aim(pos, self.columns_across());
        }
        let (frames, bringing) = (Cell::new(0), self.bringing.clone());
        self.page.add_tick_callback(move |page, _| {
            if bringing.get().0 != turn {
                return glib::ControlFlow::Break;
            }
            frames.set(frames.get() + 1);
            if !found(page) && frames.get() < 20 {
                return glib::ControlFlow::Continue;
            }
            bringing.set((turn, false));
            glib::ControlFlow::Break
        });
    }

    /// How the folder shown is to be grouped now. A search shows a plain list, and so does an
    /// icon view of very many files.
    fn grouping(&self) -> Option<groups::By> {
        if !self.query.borrow().is_empty() || self.view.get() == View::Grid && self.sorted.n_items() > groups::MOST {
            return None;
        }
        groups::of(&self.location(), &groups::saved())
    }

    /// Whether the icon view is in groups.
    fn paged(&self) -> bool {
        self.view.get() == View::Grid && self.dates.by().is_some()
    }

    /// Groups the folder as its setting says, keeping what's picked.
    pub fn sync_groups(self: &Rc<Self>) {
        // The folder before still shows: it's regrouped as the next one takes its place.
        if !self.dir.swapping() {
            self.regroup(self.grouping());
        }
        self.arrange();
    }

    fn regroup(self: &Rc<Self>, by: Option<groups::By>) {
        if by == self.dates.by() {
            return;
        }
        self.dir.clear_stale();
        self.dates.set(by);
        if self.paged() {
            // Before the new order, which it would take in for nothing.
            self.grid.set_model(None::<&gtk::MultiSelection>);
        }
        self.reorder();
        self.arrange();
    }

    /// Puts the files in the order of their groups again.
    fn reorder(self: &Rc<Self>) {
        let picked: std::collections::HashSet<String> = self.selected_files().iter().map(|f| f.uri().to_string()).collect();
        let hush = self.hush.replace(true);
        self.grouper.changed(gtk::SorterChange::Different);
        self.sections.regroup();
        self.hush.set(hush);
        if !picked.is_empty() {
            let set = gtk::Bitset::new_empty();
            (0..self.tree.n_items()).filter(|i| self.info_at(*i).and_then(|i| file_of(&i)).is_some_and(|f| picked.contains(f.uri().as_str()))).for_each(|i| {
                set.add(i);
            });
            self.sel.set_selection(&set, &gtk::Bitset::new_range(0, self.tree.n_items()));
        }
        self.after_change();
    }

    /// Shows the plain grid or the one in groups, and the list's titles.
    fn arrange(self: &Rc<Self>) {
        let paged = self.paged();
        if paged {
            self.grid.set_model(None::<&gtk::MultiSelection>);
            let me = self.weak();
            self.page.fill(&self.sections.spans(), &self.sel, &self.anchor, |r| self.dates.title(r), |slice| {
                let grid = gtk::GridView::new(Some(slice.clone()), None::<gtk::ListItemFactory>);
                grid.set_enable_rubberband(true);
                grid.set_max_columns(64);
                grid.set_min_columns(1);
                grid.add_css_class("grid");
                if let Some(p) = me.upgrade() {
                    grid.set_factory(Some(&p.grid_factory(Some(slice))));
                }
                let (me, slice) = (me.clone(), slice.downgrade());
                grid.connect_activate(move |_, pos| {
                    if let (Some(p), Some(s)) = (me.upgrade(), slice.upgrade()) {
                        p.activate(s.start() + pos);
                    }
                });
                grid
            });
        } else {
            self.page.fill(&[], &self.sel, &self.anchor, |_| String::new(), |_| unreachable!("no group is made of none"));
            if self.grid.model().is_none() {
                self.grid.set_model(Some(&self.sel));
            }
        }
        // The other of the two may be showing.
        let (from, to) = if paged { ("grid", "groups") } else { ("groups", "grid") };
        if self.stack.visible_child_name().as_deref() == Some(from) {
            self.stack.set_visible_child_name(to);
        }
        let titled = self.view.get() == View::List && self.dates.by().is_some();
        if titled != self.list.header_factory().is_some() {
            let top = self.list.vadjustment().is_none_or(|v| v.value() < 1.0);
            self.list.set_header_factory(titled.then(|| self.title_factory()).as_ref());
            if top && titled && self.sorted.n_items() > 0 {
                self.to_top();
            }
        }
    }

    fn title_factory(self: &Rc<Self>) -> gtk::SignalListItemFactory {
        let f = gtk::SignalListItemFactory::new();
        f.connect_setup(|_, o| {
            let Some(header) = o.downcast_ref::<gtk::ListHeader>() else { return };
            let l = kit::ui::text("", "group-title");
            l.set_xalign(0.0);
            header.set_child(Some(&l));
        });
        let me = self.weak();
        f.connect_bind(move |_, o| {
            let Some(header) = o.downcast_ref::<gtk::ListHeader>() else { return };
            if let (Some(p), Some(l)) = (me.upgrade(), header.child().and_downcast::<gtk::Label>()) {
                l.set_text(&p.sections.title_at(header.start()));
            }
        });
        f
    }

    /// The row in focus in the grouped icon view.
    fn focused(&self) -> Option<u32> {
        let focus = self.root.root()?.focus().filter(|f| f.is_ancestor(&self.page))?;
        item_widgets(&focus).first().map(|(pos, _)| *pos)
    }

    /// Shift+click and the arrow keys, from one group's grid to the next: each grid only knows
    /// its own items.
    fn wire_page(self: &Rc<Self>) {
        let click = gtk::GestureClick::new();
        click.set_propagation_phase(gtk::PropagationPhase::Capture);
        let me = self.weak();
        click.connect_pressed(move |g, _, x, y| {
            let Some(p) = me.upgrade() else { return };
            let mods = g.current_event_state();
            let Some(pos) = Pane::item_at(p.page.upcast_ref(), x, y).filter(|_| mods.contains(gdk::ModifierType::SHIFT_MASK)) else { return };
            g.set_state(gtk::EventSequenceState::Claimed);
            crate::focus_pane(&p);
            p.extend_to(pos, mods.contains(gdk::ModifierType::CONTROL_MASK));
        });
        self.page.add_controller(click);
        let keys = gtk::EventControllerKey::new();
        keys.set_propagation_phase(gtk::PropagationPhase::Capture);
        let me = self.weak();
        keys.connect_key_pressed(move |_, key, _, mods| {
            let Some(p) = me.upgrade() else { return glib::Propagation::Proceed };
            if mods.intersects(gdk::ModifierType::CONTROL_MASK | gdk::ModifierType::ALT_MASK) || p.renaming.borrow().is_some() {
                return glib::Propagation::Proceed;
            }
            if matches!(key, gdk::Key::Tab | gdk::Key::ISO_Left_Tab) {
                // Once GTK has moved the focus to the next group.
                let me = me.clone();
                glib::idle_add_local_once(move || {
                    if let Some(p) = me.upgrade() && let Some(pos) = p.focused() {
                        p.scroll_to(pos, gtk::ListScrollFlags::empty());
                    }
                });
                return glib::Propagation::Proceed;
            }
            if p.move_by(key, mods.contains(gdk::ModifierType::SHIFT_MASK)) { glib::Propagation::Stop } else { glib::Propagation::Proceed }
        });
        self.page.add_controller(keys);
    }

    /// Picks from where the last pick was to `pos`, as well as what's picked with `add`.
    fn extend_to(&self, pos: u32, add: bool) {
        let from = self.anchor.get().min(self.tree.n_items().saturating_sub(1));
        self.sel.select_range(from.min(pos), from.abs_diff(pos) + 1, !add);
        self.scroll_to(pos, gtk::ListScrollFlags::FOCUS);
    }

    /// Follows an arrow key in the grouped icon view. Returns whether it was one.
    fn move_by(&self, key: gdk::Key, extend: bool) -> bool {
        use gdk::Key;
        let key = match key {
            Key::KP_Left => Key::Left,
            Key::KP_Right => Key::Right,
            Key::KP_Up => Key::Up,
            Key::KP_Down => Key::Down,
            k => k,
        };
        if !matches!(key, Key::Left | Key::Right | Key::Up | Key::Down | Key::Home | Key::End) {
            return false;
        }
        let Some(pos) = self.focused().or_else(|| self.selected_position()) else { return false };
        if let Some(to) = groups::step(&self.sections.spans(), self.columns_across(), pos, key) {
            if extend {
                self.extend_to(to, false);
            } else {
                self.anchor.set(to);
                self.sel.select_item(to, true);
                self.scroll_to(to, gtk::ListScrollFlags::FOCUS);
            }
        }
        true
    }

    /// How many items a full row of the grouped icon view holds.
    fn columns_across(&self) -> u32 {
        let across = |grid: &gtk::GridView| {
            let mut xs: Vec<i32> = item_widgets(grid.upcast_ref()).iter().filter(|(_, w)| w.is_mapped()).filter_map(|(_, w)| w.parent()?.compute_bounds(grid)).map(|b| b.x().round() as i32).collect();
            xs.sort_unstable();
            xs.dedup();
            xs.len()
        };
        self.page.grids().iter().map(across).max().unwrap_or(1).max(1) as u32
    }

    /// Selects the item called `name` and starts renaming it in place, once the directory
    /// monitor has listed it (a folder just made by New Folder).
    pub fn rename_when_listed(self: &Rc<Self>, name: &str) {
        *self.rename_new.borrow_mut() = Some(name.to_string());
        self.try_rename_new();
    }

    fn try_rename_new(self: &Rc<Self>) {
        let Some(name) = self.rename_new.borrow().clone() else { return };
        let Some(pos) = self.find_top(|f| f.name().to_str() == Some(name.as_str())) else { return };
        self.rename_new.borrow_mut().take();
        self.reveal(pos);
        let Some(info) = self.info_at(pos) else { return };
        // After the view has made and focused the new row, so the editor can sit over its name.
        let me = self.weak();
        glib::idle_add_local_once(move || {
            if let Some(p) = me.upgrade() {
                p.start_rename(info);
            }
        });
    }

    pub fn select_name(&self, name: &str) {
        match self.find_top(|f| f.name().to_str() == Some(name)) {
            Some(pos) => self.reveal(pos),
            None => *self.pending.borrow_mut() = Some(name.to_string()),
        }
    }

    /// Follows a change of the listing or its models, once the views have taken it in: never from
    /// inside the models' signals, where scrolling a view, selecting in it or swapping it for the
    /// empty folder's page upsets GTK's lists, which aborts.
    fn after_change(self: &Rc<Self>) {
        if self.changing.replace(true) {
            return;
        }
        let me = self.weak();
        // Before the next frame is laid out, so a view that slid off its top never shows so.
        glib::idle_add_local_full(glib::Priority::HIGH_IDLE, move || {
            let Some(p) = me.upgrade() else { return glib::ControlFlow::Break };
            p.changing.set(false);
            p.sync_groups();
            if !p.dir.swapping() {
                p.stack.set_can_target(true);
            }
            // GTK keeps a view on the item at its top, which sorting moves along: a big folder
            // read in parts would end up at its bottom.
            if p.top.get() && p.sorted.n_items() > 0 {
                p.to_top();
            }
            p.sync_empty();
            p.sync_status();
            if p.rename_new.borrow().is_some() {
                p.try_rename_new();
            }
            if !p.dir.is_loading() {
                p.settled();
            }
            glib::ControlFlow::Break
        });
    }

    /// Before the views take in a change to what the folder holds: the items on screen are taken
    /// in, to glide to where the change puts them once it's laid out.
    fn before_change(self: &Rc<Self>, removed: u32, added: u32) {
        if !self.root.is_mapped() || !crate::fx::on() {
            return;
        }
        // One item read again in place (a file being written, say): nothing moves.
        if (removed, added) == (1, 1) || self.hush.get() || self.gliding.get() || !self.query.borrow().is_empty() || self.dir.is_loading() || self.filtered.pending() > 0 || self.sorted.pending() > 0 {
            return;
        }
        crate::fx::settle(&self.layer);
        let Some(before) = crate::fx::capture(&self.layer, &self.units()) else { return };
        let Some(clock) = self.root.frame_clock() else { return };
        self.gliding.set(true);
        let at = glib::monotonic_time();
        let me = self.weak();
        let id: Rc<RefCell<Option<glib::SignalHandlerId>>> = Rc::new(RefCell::new(None));
        let own = id.clone();
        let before = RefCell::new(Some(before));
        // After GTK's own layout in the same frame, so the items are where the change put them.
        *id.borrow_mut() = Some(clock.connect_layout(move |clock| {
            if let Some(h) = own.borrow_mut().take() {
                clock.disconnect(h);
            }
            let Some(p) = me.upgrade() else { return };
            p.gliding.set(false);
            let Some(before) = before.borrow_mut().take() else { return };
            if glib::monotonic_time() - at < 150_000 {
                let listed = std::cell::OnceCell::new();
                crate::fx::glide(&p.layer, before, &p.units(), |uri| listed.get_or_init(|| p.listed()).contains(uri));
            }
        }));
        clock.request_phase(gtk::gdk::FrameClockPhase::LAYOUT);
    }

    /// What the view lists, on screen or not, by URI.
    fn listed(&self) -> std::collections::HashSet<String> {
        (0..self.tree.n_items()).filter_map(|i| row_info(self.tree.item(i)).and_then(|info| file_of(&info))).map(|f| f.uri().to_string()).collect()
    }

    /// The items the view shows: each one's file (by URI) and the widget it's laid out in.
    fn units(&self) -> Vec<(String, gtk::Widget)> {
        fn visit(widget: &gtk::Widget, out: &mut Vec<(String, gtk::Widget)>) {
            if let Some(item) = kit::tag::get::<glib::WeakRef<glib::Object>>(widget, "digit-item") {
                let info = item.upgrade().and_then(|o| row_info(o.property::<Option<glib::Object>>("item")));
                if let (Some(uri), Some(unit)) = (info.as_ref().and_then(file_of).map(|f| f.uri().to_string()), crate::fx::unit(widget))
                    && unit.is_mapped()
                {
                    out.push((uri, unit));
                }
                return;
            }
            let mut child = widget.first_child();
            while let Some(w) = child {
                child = w.next_sibling();
                visit(&w, out);
            }
        }
        let mut out = Vec::new();
        visit(self.view_widget(), &mut out);
        out
    }

    fn settled(&self) {
        // Not among the folder before's items, still showing a moment while this one is read.
        if self.filtered.pending() > 0 || self.sorted.pending() > 0 || self.dir.swapping() {
            return;
        }
        self.top.set(false);
        let pending = self.pending.borrow_mut().take();
        if let Some(name) = pending {
            if let Some(pos) = self.find_top(|f| f.name().to_str() == Some(name.as_str())) {
                self.reveal(pos);
            }
        }
        if let Some(e) = self.dir.error() {
            self.status.set_text(&format!("Can't open this folder: {}", e.message()));
        }
    }

    fn activate(self: &Rc<Self>, pos: u32) {
        let Some(info) = self.info_at(pos) else { return };
        let Some(file) = target_of(&info) else { return };
        if is_dir(&info) {
            self.go(&file, true);
        } else {
            ops::open(&[file]);
        }
    }

    pub fn open_selected(self: &Rc<Self>) {
        let infos = self.selected();
        if let [one] = infos.as_slice() {
            if is_dir(one) {
                if let Some(f) = target_of(one) {
                    self.go(&f, true);
                }
                return;
            }
        }
        let files: Vec<gio::File> = infos.iter().filter(|i| !is_dir(i)).filter_map(target_of).collect();
        ops::open(&files);
        for i in infos.iter().filter(|i| is_dir(i)) {
            if let Some(f) = target_of(i) {
                crate::new_tab(&f);
            }
        }
    }

    pub fn location(&self) -> gio::File {
        self.location.borrow().clone()
    }

    pub fn go(self: &Rc<Self>, file: &gio::File, record: bool) {
        if file.equal(&self.location()) && self.query.borrow().is_empty() {
            return;
        }
        self.cancel_rename();
        // What was picked belongs to the folder left; it still shows a moment while the new one
        // is read, and must not pick anything there meanwhile.
        self.sel.unselect_all();
        let from = self.location.replace(file.clone());
        self.hush.set(true);
        if record {
            self.history.borrow_mut().push(from.clone());
            self.future.borrow_mut().clear();
        }
        self.stop_hunt();
        self.query.borrow_mut().clear();
        self.filtered.set_model(Some(self.dir.model()));
        self.search_cache.borrow_mut().take();
        self.found.remove_all();
        self.filter.changed(gtk::FilterChange::LessStrict);
        self.typed.borrow_mut().0.clear();
        self.dir.set_file(Some(file).filter(|f| !crate::downloads::is(f)));
        self.sync_center();
        // The folder left still shows a moment while this one is read: nothing in it takes a
        // click meanwhile, which would open or drag what belongs to the folder before.
        self.stack.set_can_target(!self.dir.swapping());
        *self.pending.borrow_mut() = from.parent().filter(|p| p.equal(file)).and_then(|_| from.basename()).and_then(|n| n.to_str().map(str::to_string));
        // Opened at its top, unless it's to show the folder just left.
        self.top.set(self.pending.borrow().is_none());
        self.hush.set(false);
        crate::location_changed(self);
        kit::app::trim_later(1200);
    }

    pub fn back(self: &Rc<Self>) {
        let prev = self.history.borrow_mut().pop();
        if let Some(f) = prev {
            self.future.borrow_mut().push(self.location());
            self.go(&f, false);
        }
    }

    pub fn forward(self: &Rc<Self>) {
        let next = self.future.borrow_mut().pop();
        if let Some(f) = next {
            self.history.borrow_mut().push(self.location());
            self.go(&f, false);
        }
    }

    pub fn up(self: &Rc<Self>) {
        if let Some(p) = self.location().parent() {
            self.go(&p, true);
        }
    }

    pub fn can_back(&self) -> bool {
        !self.history.borrow().is_empty()
    }

    pub fn can_forward(&self) -> bool {
        !self.future.borrow().is_empty()
    }

    pub fn refresh(self: &Rc<Self>) {
        let f = self.location();
        if crate::downloads::is(&f) {
            return;
        }
        self.dir.set_file(Some(&f));
        self.stop_hunt();
        self.search_cache.borrow_mut().take();
        if self.filtered.model().is_some_and(|model| model == self.found) {
            self.queue_hunt();
        }
    }

    pub fn selected(&self) -> Vec<gio::FileInfo> {
        let set = self.sel.selection();
        let mut out = Vec::new();
        if let Some((mut iter, first)) = gtk::BitsetIter::init_first(&set) {
            let mut cur = Some(first);
            while let Some(pos) = cur {
                if let Some(info) = self.info_at(pos) {
                    out.push(info);
                }
                cur = iter.next();
            }
        }
        out
    }

    pub fn selected_files(&self) -> Vec<gio::File> {
        self.selected().iter().filter_map(file_of).collect()
    }

    pub fn all(&self) -> Vec<gio::FileInfo> {
        (0..self.tree.n_items()).filter_map(|i| self.info_at(i)).collect()
    }

    pub fn view(&self) -> View {
        self.view.get()
    }

    /// The file at `pos` in the views.
    pub fn info_at(&self, pos: u32) -> Option<gio::FileInfo> {
        row_info(self.tree.item(pos))
    }

    /// Where the first of this folder's own items (not one inside an opened folder) that
    /// `want` accepts is.
    fn find_top(&self, want: impl Fn(&gio::FileInfo) -> bool) -> Option<u32> {
        (0..self.tree.n_items()).find(|&i| {
            self.tree.row(i).is_some_and(|r| r.depth() == 0) && self.info_at(i).is_some_and(|f| want(&f))
        })
    }

    /// Closes every folder opened in the list.
    fn close_folders(&self) {
        for i in (0..self.tree.n_items()).rev() {
            if let Some(row) = self.tree.row(i).filter(|r| r.depth() == 0 && r.is_expanded()) {
                row.set_expanded(false);
            }
        }
    }

    pub fn set_view(self: &Rc<Self>, v: View) {
        // Only the list opens folders in place.
        if v != View::List {
            self.close_folders();
        }
        self.view.set(v);
        self.stack.set_visible_child_name(match v {
            View::Grid if self.paged() => "groups",
            View::Grid => "grid",
            View::List => "list",
        });
        self.sync_groups();
        // Each view keeps its own icon size; the slider shows this one's. Moving it comes back
        // to `zoom_to`, which finds the size already taken.
        self.sizes.set_value(self.zoom_step() as f64);
    }

    /// The current view's icon size step.
    fn zoom_step(&self) -> usize {
        match self.view.get() {
            View::Grid => self.zoom.get(),
            View::List => self.list_zoom.get(),
        }
    }

    pub fn zoom_by(self: &Rc<Self>, d: i32) {
        self.zoom_to((self.zoom_step() as i32 + d).clamp(0, SIZES.len() as i32 - 1) as usize);
    }

    pub fn zoom_to(self: &Rc<Self>, z: usize) {
        let z = z.min(SIZES.len() - 1);
        if z == self.zoom_step() {
            return;
        }
        if self.view.get() == View::List {
            let from = LIST_SIZES[self.list_zoom.get()] as f64;
            self.list_zoom.set(z);
            self.sizes.set_value(z as f64);
            let _ = kit::prefs::set("files_list_zoom", toml::Value::Integer(z as i64));
            let me = self.weak();
            self.glide_icons(from as i32, LIST_SIZES[z], move |px| {
                let Some(p) = me.upgrade() else { return };
                for (_, cell) in item_widgets(p.list.upcast_ref()) {
                    if let Some(img) = cell.first_child().and_downcast::<gtk::Image>() {
                        img.set_pixel_size(px);
                    }
                }
            }, |p| p.size_list());
            return;
        }
        let from = SIZES[self.zoom.get()] as f64;
        self.zoom.set(z);
        // Moving the slider comes back here and stops above, the size already taken.
        self.sizes.set_value(z as f64);
        let _ = kit::prefs::set("files_zoom", toml::Value::Integer(z as i64));
        if self.view.get() != View::Grid || !self.view_widget().is_mapped() {
            self.rebind();
            return;
        }
        // Grow or shrink the icons on screen smoothly, then rebind once at the new size so
        // thumbnails load at the right resolution.
        use kit::motion::Tween;
        let mut t = Tween::still(from);
        t.go(SIZES[z] as f64, glib::monotonic_time(), 200, kit::motion::STANDARD);
        let generation = self.zoom_gen.get() + 1;
        self.zoom_gen.set(generation);
        let me = self.weak();
        self.view_widget().add_tick_callback(move |_, clock| {
            let Some(p) = me.upgrade() else { return glib::ControlFlow::Break };
            if p.zoom_gen.get() != generation {
                return glib::ControlFlow::Break;
            }
            let now = clock.frame_time();
            let px = t.value(now).round() as i32;
            let room = square(px);
            let grids = if p.paged() { p.page.grids() } else { vec![p.grid.clone()] };
            for grid in grids {
                let mut cell = grid.first_child();
                while let Some(c) = cell {
                    if let Some(frame) = c.first_child().and_then(|b| b.first_child()) {
                        frame.set_size_request(room, room);
                        if let Some(img) = frame.first_child().and_downcast::<gtk::Image>() {
                            img.set_pixel_size(px);
                        }
                    }
                    cell = c.next_sibling();
                }
            }
            if !t.settled(now) {
                return glib::ControlFlow::Continue;
            }
            p.rebind();
            glib::ControlFlow::Break
        });
    }

    /// Grows or shrinks icons from `from` to `to` px as the grid's do, `step` sizing them each
    /// frame, then `done` gives them artwork made for the new size. A newer resize takes over.
    fn glide_icons(self: &Rc<Self>, from: i32, to: i32, step: impl Fn(i32) + 'static, done: impl Fn(&Rc<Self>) + 'static) {
        use kit::motion::Tween;
        let generation = self.zoom_gen.get() + 1;
        self.zoom_gen.set(generation);
        if !self.root.is_mapped() {
            return done(self);
        }
        let mut t = Tween::still(from as f64);
        t.go(to as f64, glib::monotonic_time(), 200, kit::motion::STANDARD);
        let me = self.weak();
        self.root.add_tick_callback(move |_, clock| {
            let Some(p) = me.upgrade() else { return glib::ControlFlow::Break };
            if p.zoom_gen.get() != generation {
                return glib::ControlFlow::Break;
            }
            let now = clock.frame_time();
            step(t.value(now).round() as i32);
            if !t.settled(now) {
                return glib::ControlFlow::Continue;
            }
            done(&p);
            glib::ControlFlow::Break
        });
    }

    /// Sizes the list's icons on screen to its step; the rest take it as they're bound.
    fn size_list(&self) {
        let px = LIST_SIZES[self.list_zoom.get()];
        for (pos, cell) in item_widgets(self.list.upcast_ref()) {
            let (Some(img), Some(info)) = (cell.first_child().and_downcast::<gtk::Image>(), self.info_at(pos)) else { continue };
            match is_dir(&info).then(|| target_of(&info)).flatten() {
                Some(dir) => crate::art::set(&img, &dir, px),
                None => img.set_pixel_size(px),
            }
        }
    }

    fn rebind(self: &Rc<Self>) {
        self.grid.set_factory(None::<&gtk::ListItemFactory>);
        self.grid.set_factory(Some(&self.grid_factory(None)));
        for grid in self.page.grids() {
            let slice = grid.model().and_downcast::<Slice>();
            grid.set_factory(None::<&gtk::ListItemFactory>);
            grid.set_factory(Some(&self.grid_factory(slice.as_ref())));
        }
    }

    pub fn hidden(&self) -> bool {
        self.hidden.get()
    }

    pub fn set_hidden(self: &Rc<Self>, on: bool) {
        if self.hidden.replace(on) == on {
            return;
        }
        self.stop_hunt();
        self.search_cache.borrow_mut().take();
        self.filter.changed(gtk::FilterChange::Different);
        if self.filtered.model().is_some_and(|model| model == self.found) {
            self.queue_hunt();
        }
    }

    /// Shows the list columns that fit in `width`: Kind gives way first, then Modified, then
    /// Size, so a narrow window keeps the names readable instead of cutting the view off.
    pub fn fit_columns(&self, width: f64) {
        for (i, c) in self.columns.borrow().iter().enumerate() {
            let room = match i {
                1 => 380.0,
                2 => 540.0,
                3 => 720.0,
                _ => 0.0,
            };
            if c.is_visible() != (width >= room) {
                c.set_visible(width >= room);
            }
        }
    }

    pub fn sort_by(&self, column: usize, descending: bool) {
        if let Some(c) = self.columns.borrow().get(column) {
            self.list.sort_by_column(Some(c), if descending { gtk::SortType::Descending } else { gtk::SortType::Ascending });
        }
    }

    /// Draws every item again in place (cut ones dim): nothing moves, so nothing glides.
    pub fn redraw_items(&self) {
        let n = self.sorted.n_items();
        if n > 0 {
            self.hush.set(true);
            self.sorted.items_changed(0, n, n);
            self.hush.set(false);
        }
    }

    pub fn focus(&self) {
        if crate::downloads::is(&self.location()) {
            self.center.root.child_focus(gtk::DirectionType::TabForward);
            return;
        }
        match self.view.get() {
            View::Grid if self.paged() => self.focused().is_some() || self.page.child_focus(gtk::DirectionType::TabForward),
            View::Grid => self.grid.grab_focus(),
            View::List => self.list.grab_focus(),
        };
    }

    /// The widget showing this folder's items in the current view.
    fn view_widget(&self) -> &gtk::Widget {
        match self.view.get() {
            View::Grid if self.paged() => self.page.upcast_ref(),
            View::Grid => self.grid.upcast_ref(),
            View::List => self.list.upcast_ref(),
        }
    }

    pub fn query(&self) -> String {
        self.query.borrow().clone()
    }

    pub fn search(self: &Rc<Self>, q: &str, deep: bool) {
        let q = search::normalize(q);
        let previous = self.query();
        let recursive = !q.is_empty() && deep && self.location().is_native();
        let showing_found = self.filtered.model().is_some_and(|model| model == self.found);
        if q == previous && recursive == showing_found {
            return;
        }
        let reuse = self.search_cache.borrow().as_ref().is_some_and(|cache| cache.can_narrow(&previous, &q));
        self.stop_hunt();
        *self.query.borrow_mut() = q.clone();
        self.hush.set(true);
        self.sync_groups();
        if !recursive {
            self.filtered.set_model(Some(self.dir.model()));
            self.filter.changed(gtk::FilterChange::Different);
            self.hush.set(false);
            self.sync_status();
            return;
        }
        self.filtered.set_model(Some(&self.found));
        self.filter.changed(gtk::FilterChange::Different);
        self.hush.set(false);
        self.sync_status();
        if !reuse {
            self.queue_hunt();
        }
    }

    fn queue_hunt(self: &Rc<Self>) {
        let me = self.weak();
        let generation = self.hunt_generation.get();
        let source = glib::timeout_add_local_once(search::DEBOUNCE, move || {
            let Some(p) = me.upgrade() else { return };
            if p.hunt_generation.get() != generation {
                return;
            }
            p.hunt_debounce.borrow_mut().take();
            p.start_hunt(generation);
        });
        *self.hunt_debounce.borrow_mut() = Some(source);
    }

    fn start_hunt(self: &Rc<Self>, generation: u64) {
        let Some(root) = self.location().path() else { return };
        self.search_cache.borrow_mut().take();
        self.found.remove_all();
        let q = self.query();
        let searched = q.clone();
        let cancel = gio::Cancellable::new();
        *self.hunt.borrow_mut() = Some(cancel.clone());
        let show_hidden = self.hidden.get();
        let (tx, rx) = std::sync::mpsc::sync_channel(2);
        std::thread::spawn(move || {
            let outcome = search::scan(&root, &q, show_hidden, &cancel,
                |path| search::Hit::read(path, ATTRS, show_hidden, &cancel),
                |batch| search::send(&tx, search::Message::Batch(batch), &cancel));
            search::send(&tx, search::Message::Finished(outcome), &cancel);
        });
        let me = self.weak();
        let source = glib::timeout_add_local(search::BATCH_INTERVAL, move || {
            let Some(p) = me.upgrade() else { return glib::ControlFlow::Break };
            if p.hunt_generation.get() != generation {
                return glib::ControlFlow::Break;
            }
            // One bounded batch per tick: never drain a backlog in one frame.
            match rx.try_recv() {
                Ok(search::Message::Batch(batch)) => {
                    p.add_found(batch);
                    return glib::ControlFlow::Continue;
                }
                Ok(search::Message::Finished(outcome)) => {
                    *p.search_cache.borrow_mut() = Some(search::Cache { query: searched.clone(), outcome });
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => return glib::ControlFlow::Continue,
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {}
            }
            p.hunt_source.borrow_mut().take();
            p.hunt.borrow_mut().take();
            p.sync_status();
            glib::ControlFlow::Break
        });
        *self.hunt_source.borrow_mut() = Some(source);
    }

    fn add_found(&self, batch: Vec<search::Hit>) {
        let room = search::RESULT_LIMIT.saturating_sub(self.found.n_items() as usize);
        let items: Vec<gio::FileInfo> = batch.into_iter().take(room).map(search::Hit::into_info).collect();
        self.found.extend_from_slice(&items);
    }

    fn stop_hunt(&self) {
        self.hunt_generation.set(self.hunt_generation.get().wrapping_add(1));
        let cancel = self.hunt.borrow_mut().take();
        if let Some(cancel) = cancel {
            cancel.cancel();
        }
        let debounce = self.hunt_debounce.borrow_mut().take();
        if let Some(source) = debounce {
            source.remove();
        }
        let pending = self.hunt_source.borrow_mut().take();
        if let Some(source) = pending {
            source.remove();
        }
    }

    fn sync_empty(&self) {
        let empty = self.sorted.n_items() == 0 && !self.dir.is_loading();
        self.empty.set_visible(empty);
        if let Some(l) = self.empty.last_child().and_downcast::<gtk::Label>() {
            l.set_text(if !self.query.borrow().is_empty() {
                "Nothing matches"
            } else if self.dir.error().is_some() {
                "Can't open this folder"
            } else {
                "This folder is empty"
            });
        }
    }

    fn sync_status(&self) {
        let n = self.sorted.n_items();
        let picked = self.selected();
        let capped = !self.query.borrow().is_empty() && self.found.n_items() as usize >= search::RESULT_LIMIT;
        let text = if picked.is_empty() && capped {
            format!("Showing the first {} results · Type more to narrow them", search::RESULT_LIMIT)
        } else if picked.is_empty() {
            format!("{n} item{}", if n == 1 { "" } else { "s" })
        } else {
            let bytes: i64 = picked.iter().filter(|i| !is_dir(i)).map(|i| i.size()).sum();
            let mut t = format!("{n} item{} · {} selected", if n == 1 { "" } else { "s" }, picked.len());
            if bytes > 0 {
                t.push_str(&format!(" · {}", size_text(bytes as u64)));
            }
            t
        };
        self.status.set_text(&text);
    }
}

impl Drop for Pane {
    fn drop(&mut self) {
        self.stop_hunt();
    }
}

#[cfg(test)]
mod drag_tests {
    use super::*;

    fn assert_grab(g: &DragGeometry, grab: (f64, f64)) {
        assert!((grab.0 + g.shift.0 - g.hotspot.0 as f64).abs() < 1e-9);
        assert!((grab.1 + g.shift.1 - g.hotspot.1 as f64).abs() < 1e-9);
        assert!(g.hotspot.0 >= 0 && (g.hotspot.0 as f64) < g.size.0);
        assert!(g.hotspot.1 >= 0 && (g.hotspot.1 as f64) < g.size.1);
    }

    fn assert_contains(g: &DragGeometry, rect: (f64, f64, f64, f64)) {
        assert!(rect.0 + g.shift.0 >= 0.0);
        assert!(rect.1 + g.shift.1 >= 0.0);
        assert!(rect.0 + rect.2 + g.shift.0 <= g.size.0);
        assert!(rect.1 + rect.3 + g.shift.1 <= g.size.1);
    }

    #[test]
    fn fractional_grabs_stay_under_pointer_at_every_scale() {
        for scale in [0, 1, 2, 3] {
            for grab in [(0.0, 0.0), (13.25, 42.75), (97.99, 130.01)] {
                let g = drag_geometry(&[(120.5, 144.25)], grab, None, scale);
                assert_grab(&g, grab);
                assert_contains(&g, (0.0, 0.0, 120.5, 144.25));
                // Moving the pointer preserves the same world-space grab, without
                // multiplying the logical hotspot by the output scale.
                let pointer = (901.5, 210.25);
                let world = (pointer.0 - g.hotspot.0 as f64 + g.shift.0 + grab.0,
                             pointer.1 - g.hotspot.1 as f64 + g.shift.1 + grab.1);
                assert_eq!(world, pointer);
            }
        }
    }

    #[test]
    fn grid_zoom_and_list_artwork_keep_the_relative_press_at_desktop_size() {
        let target = preview_regions((64.0, 64.0), 32.0);
        for px in SIZES.into_iter().chain([22]) {
            let px = px as f64;
            let source = [(20.0, 12.0, px, px), (6.0, px + 30.0, 200.0, 32.0)];
            for (rx, ry) in [(0.0, 0.0), (0.25, 0.75), (0.5, 0.5), (1.0, 1.0)] {
                let grab = preview_grab((20.0 + px * rx, 12.0 + px * ry), source, target);
                assert_eq!(grab, (24.0 + 64.0 * rx, 64.0 * ry));
                let g = drag_geometry(&[DRAG_CELL], grab, None, 2);
                assert_grab(&g, grab);
                assert_eq!(g.size, (114.0, 118.0));
            }
        }
    }

    #[test]
    fn names_and_list_metadata_map_into_the_compact_name_instead_of_a_wide_surface() {
        let target = preview_regions((64.0, 64.0), 32.0);
        let source = [(0.0, 0.0, 22.0, 22.0), (32.0, 0.0, 300.0, 22.0)];
        for (pointer, expected) in [((107.0, 16.5), (31.0, 94.0)), ((840.75, 11.0), (106.0, 86.0))] {
            let grab = preview_grab(pointer, source, target);
            assert_eq!(grab, expected);
            let g = drag_geometry(&[DRAG_CELL], grab, None, 2);
            assert_grab(&g, grab);
            assert_eq!(g.size, (114.0, 118.0));
        }
    }

    #[test]
    fn nonsquare_thumbnails_fit_64_pixels_and_keep_the_same_press() {
        for (aspect, expected) in [(2.0, (64.0, 32.0)), (0.5, (32.0, 64.0)), (0.0, (64.0, 64.0))] {
            let size = artwork_size(aspect, DRAG_ICON);
            assert_eq!(size, expected);
            let source = preview_regions(artwork_size(aspect, 176.0), 32.0);
            let target = preview_regions(size, 32.0);
            let art = source[0];
            let grab = preview_grab((art.0 + art.2 * 0.25, art.1 + art.3 * 0.75), source, target);
            assert_eq!(grab, (target[0].0 + size.0 * 0.25, target[0].1 + size.1 * 0.75));
        }
    }

    #[test]
    fn stack_bounds_include_different_card_sizes_and_count_badge() {
        let sizes = [(80.0, 100.0), (160.25, 40.5), (110.75, 120.25)];
        let g = drag_geometry(&sizes, (12.75, 24.25), Some((96.0, 28.0)), 2);
        assert_grab(&g, (12.75, 24.25));
        for (i, (w, h)) in sizes.into_iter().enumerate() {
            assert_contains(&g, (stack_offset(i), stack_offset(i), w, h));
        }
        assert_contains(&g, (-16.0, 0.0, 96.0, 28.0));
    }

    #[test]
    fn stack_is_capped_at_three_and_single_item_keeps_its_size() {
        let sizes = [DRAG_CELL; 4];
        let single = drag_geometry(&sizes[..1], (15.0, 20.0), None, 1);
        assert_eq!(single.size, (114.0, 118.0));
        let three = drag_geometry(&sizes[..3], (15.0, 20.0), None, 1);
        let four = drag_geometry(&sizes, (15.0, 20.0), None, 1);
        assert_eq!(three.size, (130.0, 134.0));
        assert_eq!(four.size, three.size);
        assert_eq!(four.hotspot, three.hotspot);
    }
}

// GTK editable offsets count characters, not UTF-8 bytes.
pub fn rename_selection(name: &str, folder: bool) -> (i32, i32) {
    let end = if folder || name.starts_with('.') { name.len() } else {
        name.rfind('.').filter(|&i| i > 0 && i + 1 < name.len()).unwrap_or(name.len())
    };
    (0, name[..end].chars().count() as i32)
}

pub fn validate_name(name: &str, exists: bool) -> Result<(), &'static str> {
    if name.is_empty() { Err("Enter a name") }
    else if name.contains('/') || name.contains('\0') || name == "." || name == ".." { Err("Invalid name") }
    else if exists { Err("That name already exists") }
    else { Ok(()) }
}

pub struct TrashFlight {
    pub uri: String,
    x: f32,
    y: f32,
    size: i32,
    icon: String,
}

impl TrashFlight {
    // Same socket and JSON word-array protocol as digitctl. Called by the
    // operation worker after a successful trash; never blocks the GTK thread.
    pub fn send(&self) {
        use std::io::Write;
        use std::os::unix::net::UnixStream;
        let dir = std::env::var_os("XDG_RUNTIME_DIR").map(std::path::PathBuf::from).unwrap_or_else(std::env::temp_dir);
        let Ok(mut stream) = UnixStream::connect(dir.join("digit.sock")) else { return };
        let _ = stream.set_write_timeout(Some(Duration::from_millis(100)));
        let words = ["trash-fly".to_string(), std::process::id().to_string(), self.x.to_string(), self.y.to_string(), self.size.to_string(), self.icon.clone()];
        let quoted: Vec<String> = words.iter().map(|word| {
            let mut out = String::from("\"");
            for c in word.chars() {
                match c {
                    '"' => out.push_str("\\\""),
                    '\\' => out.push_str("\\\\"),
                    c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
                    c => out.push(c),
                }
            }
            out.push('"');
            out
        }).collect();
        let _ = writeln!(stream, "[{}]", quoted.join(","));
    }
}

#[cfg(test)]
mod rename_tests {
    use super::{Pane, rename_selection, validate_name};
    use gtk::{gio, glib, prelude::*};

    fn settle(ms: u64, done: impl Fn() -> bool) -> bool {
        let ctx = glib::MainContext::default();
        let end = std::time::Instant::now() + std::time::Duration::from_millis(ms);
        while std::time::Instant::now() < end {
            ctx.iteration(false);
            if done() {
                return true;
            }
        }
        done()
    }

    #[test]
    fn in_the_list_a_row_is_its_files_all_along() {
        if !crate::alone("pane::rename_tests::in_the_list_a_row_is_its_files_all_along") || gtk::init().is_err() {
            return;
        }
        let dir = std::env::temp_dir().join(format!("digit-row-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        for i in 0..3 {
            std::fs::write(dir.join(format!("{i}")), "x").unwrap();
        }
        let pane = Pane::new(&gio::File::for_path(&dir));
        pane.stack.set_visible_child_name("list");
        let win = gtk::Window::new();
        win.set_default_size(900, 500);
        win.set_child(Some(&pane.root));
        win.present();
        let list = pane.list.clone().upcast::<gtk::Widget>();
        let at = |x: f64, y: f64| Pane::item_at(&list, x, y);
        // Down along the name until each file was met, then across its row.
        let rows = || (0..3).map(|pos| (0..list.height()).find(|y| at(40.0, *y as f64) == Some(pos))).collect::<Option<Vec<i32>>>();
        assert!(settle(3000, || rows().is_some()), "the files never showed");
        for (pos, top) in rows().unwrap().into_iter().enumerate() {
            let missed: Vec<i32> = (8..list.width() - 8).step_by(20).filter(|x| at(*x as f64, top as f64 + 8.0) != Some(pos as u32)).collect();
            assert!(missed.is_empty(), "row {pos} of {} misses {missed:?}", list.width());
        }
        assert_eq!(at(40.0, list.height() as f64 - 4.0), None, "below the last file is the folder");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn the_folder_left_takes_no_clicks_while_the_next_is_read() {
        if !crate::alone("pane::rename_tests::the_folder_left_takes_no_clicks_while_the_next_is_read") || gtk::init().is_err() {
            return;
        }
        let dir = std::env::temp_dir().join(format!("digit-go-{}", std::process::id()));
        for (sub, n) in [("a", 2), ("b", 2)] {
            std::fs::create_dir_all(dir.join(sub)).unwrap();
            for i in 0..n {
                std::fs::write(dir.join(sub).join(format!("{i}")), "x").unwrap();
            }
        }
        let pane = Pane::new(&gio::File::for_path(dir.join("a")));
        let win = gtk::Window::new();
        win.set_child(Some(&pane.root));
        win.present();
        assert!(settle(3000, || pane.info_at(1).is_some()), "the first folder never listed");
        pane.go(&gio::File::for_path(dir.join("b")), true);
        assert!(!pane.stack.can_target(), "the folder left still takes clicks");
        assert!(settle(3000, || pane.stack.can_target()), "the new folder never took clicks");
        assert!(pane.info_at(0).and_then(|i| super::file_of(&i)).is_some_and(|f| f.parent().is_some_and(|p| p.equal(&gio::File::for_path(dir.join("b"))))));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn the_line_break_enter_types_commits_the_new_name_and_one_pasted_joins_up() {
        if !crate::alone("pane::rename_tests::the_line_break_enter_types_commits_the_new_name_and_one_pasted_joins_up") || gtk::init().is_err() {
            return;
        }
        let dir = std::env::temp_dir().join(format!("digit-rename-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("old"), "x").unwrap();
        let pane = Pane::new(&gio::File::for_path(&dir));
        let win = gtk::Window::new();
        win.set_child(Some(&pane.root));
        win.present();
        assert!(settle(3000, || pane.info_at(0).is_some()), "the folder never listed");
        pane.start_rename(pane.info_at(0).unwrap());
        let buffer = pane.editor.buffer();
        // Pasted across lines: it joins up, and nothing is renamed yet.
        buffer.set_text("");
        buffer.insert_at_cursor("ne\nw");
        assert_eq!(pane.editor_text(), "new");
        assert!(dir.join("old").exists());
        // Enter types a line break: that commits.
        buffer.insert_at_cursor("\n");
        assert!(settle(3000, || dir.join("new").exists()), "Enter didn't rename");
        assert!(pane.renaming.borrow().is_none());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn selects_stem_using_character_offsets() {
        assert_eq!(rename_selection("résumé.tar.gz", false), (0, 10));
        assert_eq!(rename_selection("photo.png", false), (0, 5));
    }

    #[test]
    fn selects_whole_folders_dotfiles_and_extensionless_names() {
        for (name, folder) in [("folder.ext", true), ("README", false), (".config.json", false), ("name.", false), ("", false)] {
            assert_eq!(rename_selection(name, folder), (0, name.chars().count() as i32));
        }
    }

    #[test]
    fn rejects_empty_invalid_and_existing_names() {
        for name in ["", ".", "..", "a/b", "bad\0name"] { assert!(validate_name(name, false).is_err()); }
        assert!(validate_name("sibling", true).is_err());
        for name in ["file.txt", ".hidden", " spaced ", "日本語"] { assert!(validate_name(name, false).is_ok()); }
    }
}


#[cfg(test)]
mod group_tests {
    use super::*;

    fn settle(ms: u64, done: impl Fn() -> bool) -> bool {
        let ctx = glib::MainContext::default();
        let end = Instant::now() + Duration::from_millis(ms);
        while Instant::now() < end {
            ctx.iteration(false);
            if done() {
                return true;
            }
        }
        done()
    }

    /// Until the view has taken everything in and is laid out.
    fn rest(p: &Pane) {
        settle(120, || false);
        assert!(settle(6000, || !p.changing.get() && !p.dir.is_loading() && (!p.paged() || p.page.placed() && !p.bringing.get().1)), "never laid out");
    }

    fn put(dir: &std::path::Path, name: &str, days: u64) {
        let f = std::fs::File::create(dir.join(name)).unwrap();
        f.set_modified(std::time::SystemTime::now() - Duration::from_secs(days * 86400)).unwrap();
    }

    fn open(dir: &std::path::Path) -> (Rc<Pane>, gtk::Window) {
        groups::save(&gio::File::for_path(dir), true).unwrap();
        let pane = Pane::new(&gio::File::for_path(dir));
        let win = gtk::Window::new();
        win.set_default_size(700, 500);
        win.set_child(Some(&pane.root));
        win.present();
        (pane, win)
    }

    fn names(infos: Vec<gio::FileInfo>) -> Vec<String> {
        infos.iter().map(|i| i.display_name().to_string()).collect()
    }

    fn lens(p: &Pane) -> Vec<u32> {
        p.page.grids().iter().map(|g| g.model().map_or(0, |m| m.n_items())).collect()
    }

    #[test]
    fn groups_share_one_selection_and_keep_it_as_they_come_and_go() {
        if !crate::alone("pane::group_tests::groups_share_one_selection_and_keep_it_as_they_come_and_go") || gtk::init().is_err() {
            return;
        }
        let dir = std::env::temp_dir().join(format!("digit-groups-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("folder")).unwrap();
        std::fs::write(dir.join("folder/inside"), "x").unwrap();
        for (name, days) in [("z", 0), ("y", 0), ("b", 400), ("c", 400), ("a", 4000)] {
            put(&dir, name, days);
        }
        let (p, win) = open(&dir);
        assert!(settle(3000, || lens(&p) == [3, 2, 1]), "{:?}", lens(&p));
        rest(&p);
        assert_eq!(names(p.all()), ["folder", "y", "z", "b", "c", "a"], "newest group first, folders first in it, then by name");

        // Every item answers for its own row, whichever grid it's in.
        for (pos, w) in item_widgets(p.page.upcast_ref()) {
            let b = w.compute_bounds(&p.page).unwrap();
            assert_eq!(Pane::item_at(p.page.upcast_ref(), (b.x() + b.width() / 2.0) as f64, (b.y() + 10.0) as f64), Some(pos));
        }

        // Picking in one group lets go of another's.
        let model = |k: usize| p.page.grids()[k].model().unwrap();
        model(0).select_item(1, true);
        model(1).select_item(1, true);
        assert_eq!(names(p.selected()), ["c"]);
        assert!(!model(0).is_selected(1) && model(1).is_selected(1));
        // Shift+click and arrow keys go from group to group.
        p.extend_to(1, false);
        assert_eq!(names(p.selected()), ["y", "z", "b", "c"]);
        p.extend_to(5, false);
        assert_eq!(names(p.selected()), ["c", "a"], "still from where it began");
        model(0).select_item(2, true);
        p.scroll_to(2, gtk::ListScrollFlags::FOCUS);
        rest(&p);
        assert_eq!(p.focused(), Some(2));
        p.move_by(gdk::Key::Right, false);
        rest(&p);
        assert_eq!((names(p.selected()), p.focused()), (vec!["b".to_string()], Some(3)));
        p.move_by(gdk::Key::Up, true);
        assert_eq!(names(p.selected()), ["folder", "y", "z", "b"]);
        model(2).select_all();
        assert_eq!(p.selected().len(), 6);

        // A name is edited over its own item.
        let info = p.info_at(4).unwrap();
        p.start_rename(info);
        rest(&p);
        let label = p.rename_label.borrow().as_ref().and_then(|w| w.upgrade()).and_downcast::<gtk::Label>();
        assert_eq!(label.map(|l| l.text().to_string()).as_deref(), Some("c"));
        p.cancel_rename();

        // Turned off and on, what's picked stays.
        p.sel.select_item(4, true);
        groups::save(&p.location(), false).unwrap();
        p.sync_groups();
        rest(&p);
        assert_eq!((names(p.all()), names(p.selected())), (["folder", "a", "b", "c", "y", "z"].map(String::from).to_vec(), vec!["c".to_string()]));
        assert_eq!(p.stack.visible_child_name().as_deref(), Some("grid"));
        groups::save(&p.location(), true).unwrap();
        p.sync_groups();
        rest(&p);
        assert_eq!((lens(&p), names(p.selected())), (vec![3, 2, 1], vec!["c".to_string()]));

        // Files that come and go take their groups along.
        put(&dir, "new", 0);
        std::fs::remove_file(dir.join("a")).unwrap();
        assert!(settle(3000, || lens(&p) == [4, 2]), "{:?}", lens(&p));
        put(&dir, "older", 5000);
        assert!(settle(3000, || lens(&p) == [4, 2, 1]), "{:?}", lens(&p));

        // A search is one plain list.
        p.search("o", false);
        rest(&p);
        assert_eq!((p.paged(), names(p.all())), (false, vec!["folder".to_string(), "older".to_string()]));
        p.search("", false);
        rest(&p);
        assert_eq!(lens(&p), [4, 2, 1]);

        // In the list what's in an opened folder stays with it.
        p.set_view(View::List);
        rest(&p);
        assert!(p.list.header_factory().is_some());
        assert!(settle(3000, || p.list.vadjustment().is_some_and(|v| v.value() == 0.0)), "the first title is above the view");
        p.tree.row(0).unwrap().set_expanded(true);
        assert!(settle(3000, || p.tree.n_items() == 8));
        rest(&p);
        assert_eq!(p.sections.spans().iter().map(|s| s.len).collect::<Vec<_>>(), [5, 2, 1]);
        assert_eq!((p.sections.section(0), p.sections.section(6)), ((0, 5), (5, 7)));
        p.set_view(View::Grid);
        rest(&p);
        assert_eq!(lens(&p), [4, 2, 1]);

        // The next folder has its own setting.
        p.go(&gio::File::for_path(dir.join("folder")), true);
        rest(&p);
        assert_eq!((p.paged(), names(p.all())), (false, vec!["inside".to_string()]));
        p.back();
        rest(&p);
        assert_eq!(lens(&p), [4, 2, 1]);
        win.destroy();
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_group_taller_than_the_view_shows_all_the_way_down() {
        if !crate::alone("pane::group_tests::a_group_taller_than_the_view_shows_all_the_way_down") || gtk::init().is_err() {
            return;
        }
        let dir = std::env::temp_dir().join(format!("digit-tall-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        for i in 0..500 {
            put(&dir, &format!("f{i:04}"), if i < 400 { 0 } else { 400 });
        }
        let (p, win) = open(&dir);
        assert!(settle(6000, || lens(&p) == [400, 100]), "{:?}", lens(&p));
        rest(&p);
        let scroll = p.page.ancestor(gtk::ScrolledWindow::static_type()).unwrap();
        let shows = |pos: u32| {
            item_widgets(p.page.upcast_ref()).into_iter().find(|(i, w)| *i == pos && w.is_mapped()).and_then(|(_, w)| w.compute_bounds(&scroll)).is_some_and(|b| b.y() >= 0.0 && b.y() + b.height() <= scroll.height() as f32)
        };
        for pos in [200, 399, 400, 499, 0] {
            p.reveal(pos);
            assert!(settle(2000, || shows(pos)), "{pos} isn't in view");
            assert_eq!(names(p.selected()), [format!("f{pos:04}")]);
        }
        // Wherever it's scrolled to, items fill the view.
        let v = scroll.downcast_ref::<gtk::ScrolledWindow>().unwrap().vadjustment();
        for k in 0..=4 {
            v.set_value((v.upper() - v.page_size()) * k as f64 / 4.0);
            rest(&p);
            let rows: std::collections::BTreeSet<i32> = item_widgets(p.page.upcast_ref()).iter().filter(|(_, w)| w.is_mapped()).filter_map(|(_, w)| w.compute_bounds(&scroll)).map(|b| b.y() as i32).filter(|y| (-60..scroll.height()).contains(y)).collect();
            assert!(rows.len() >= 2, "at {k}/4 only {rows:?}");
        }
        win.destroy();
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
