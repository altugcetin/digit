//! Files grouped by date, as Dolphin does: which group each one is in, the list's sections, and
//! the icon view's page of one grid per group. GTK's grid has no sections of its own.

use gtk::{gio, glib, prelude::*, subclass::prelude::*};
use std::cell::{Cell, OnceCell, RefCell};
use std::rc::Rc;

/// Above this many items the icon view isn't grouped: each group's grid makes its items at once.
pub const MOST: u32 = 2000;

/// The date that groups a folder.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum By {
    /// When it came into the folder, as for Downloads: a file's own date may be years older.
    Arrived,
    Modified,
}

const KEY: &str = "files_grouped";

pub fn downloads(dir: &gio::File) -> bool {
    glib::user_special_dir(glib::UserDirectory::Downloads).filter(|d| *d != glib::home_dir()).is_some_and(|d| gio::File::for_path(d).equal(dir))
}

/// Whether `dir` can be grouped: a real folder, not the trash, recent files or downloads.
pub fn can(dir: &gio::File) -> bool {
    !["trash", "recent", "digit-downloads"].iter().any(|s| dir.has_uri_scheme(s))
}

/// How `dir` is grouped. Downloads is from the start; `flipped` lists the folders set otherwise.
pub fn of(dir: &gio::File, flipped: &[String]) -> Option<By> {
    let own = downloads(dir);
    let on = can(dir) && own != flipped.iter().any(|u| *u == dir.uri());
    on.then_some(if own { By::Arrived } else { By::Modified })
}

pub fn saved() -> Vec<String> {
    kit::prefs::list(&kit::prefs::read(), KEY)
}

/// Remembers whether `dir` is grouped.
pub fn save(dir: &gio::File, on: bool) -> Result<(), String> {
    let (uri, differs) = (dir.uri().to_string(), on != downloads(dir));
    kit::prefs::edit(|t| {
        let mut list = kit::prefs::list(t, KEY);
        if list.contains(&uri) == differs {
            return false;
        }
        list.retain(|u| *u != uri);
        if differs {
            list.push(uri);
        }
        if list.is_empty() {
            t.remove(KEY);
        } else {
            t.insert(KEY.into(), toml::Value::Array(list.into_iter().map(toml::Value::String).collect()));
        }
        true
    })
}

/// When each group starts (Unix seconds) and its title, newest first, on the day of `now`.
fn calendar(now: &glib::DateTime) -> Vec<(i64, String)> {
    let day = |y: i32, m: i32, d: i32| glib::DateTime::new(&now.timezone(), y, m, d, 0, 0, 0.0).ok();
    let start = |t: &glib::DateTime| day(t.year(), t.month(), t.day_of_month());
    let mut out: Vec<(i64, String)> = Vec::new();
    // A group that would start no earlier than the one before it holds nothing: on a Monday,
    // nothing is earlier this week.
    let mut add = |t: Option<glib::DateTime>, title: String| {
        if let Some(t) = t.map(|t| t.to_unix()).filter(|t| out.last().is_none_or(|l| *t < l.0)) {
            out.push((t, title));
        }
    };
    let Some(today) = start(now) else { return out };
    // From noon, so a day with the clocks changing doesn't skip or repeat one.
    let noon = today.add_hours(12).unwrap_or(today.clone());
    let back = |days: i32| noon.add_days(-days).ok().and_then(|t| start(&t));
    let week = today.day_of_week() - 1;
    add(Some(today.clone()), "Today".into());
    add(back(1), "Yesterday".into());
    add(back(week), "Earlier This Week".into());
    add(back(week + 7), "Last Week".into());
    add(day(today.year(), today.month(), 1), "Earlier This Month".into());
    let months = today.year() * 12 + today.month() - 1;
    for m in (months - 11..months).rev() {
        let t = day(m / 12, m % 12 + 1, 1);
        let title = t.as_ref().and_then(|t| t.format("%B %Y").ok()).unwrap_or_default().to_string();
        add(t, title);
    }
    for y in (1970..=(months - 11) / 12).rev() {
        add(day(y, 1, 1), y.to_string());
    }
    out
}

/// What groups the files of one view now.
#[derive(Default)]
pub struct Dates {
    by: Cell<Option<By>>,
    starts: RefCell<Vec<(i64, String)>>,
    day: Cell<(i32, i32, i32)>,
}

impl Dates {
    pub fn by(&self) -> Option<By> {
        self.by.get()
    }

    pub fn set(&self, by: Option<By>) {
        self.by.set(by);
        self.today();
    }

    /// Follows the calendar to the present day. Returns whether the groups changed.
    pub fn today(&self) -> bool {
        let Ok(now) = glib::DateTime::now_local() else { return false };
        if self.day.replace(now.ymd()) == now.ymd() {
            return false;
        }
        *self.starts.borrow_mut() = calendar(&now);
        true
    }

    /// The group `info` is in, the newest being 0.
    pub fn rank(&self, info: &gio::FileInfo) -> u32 {
        let modified = info.attribute_uint64("time::modified") as i64;
        let created = info.attribute_uint64("time::created") as i64;
        let t = match self.by.get() {
            None => return 0,
            // Not every disk keeps when a file was made.
            Some(By::Arrived) if created > 0 => created,
            Some(_) => modified,
        };
        let starts = self.starts.borrow();
        if t <= 0 { starts.len() as u32 } else { starts.partition_point(|s| s.0 > t) as u32 }
    }

    pub fn title(&self, rank: u32) -> String {
        self.starts.borrow().get(rank as usize).map_or_else(|| "Unknown Date".into(), |s| s.1.clone())
    }
}

/// A group in a view: its rank, and where its items are.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Span {
    pub rank: u32,
    pub start: u32,
    pub len: u32,
}

mod imp {
    use super::*;

    #[derive(Default)]
    pub struct Sections {
        pub tree: OnceCell<gtk::TreeListModel>,
        pub dates: OnceCell<Rc<Dates>>,
        pub spans: RefCell<Vec<Span>>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for Sections {
        const NAME: &'static str = "DigitFilesSections";
        type Type = super::Sections;
        type Interfaces = (gio::ListModel, gtk::SectionModel);
    }

    impl ObjectImpl for Sections {}

    impl ListModelImpl for Sections {
        fn item_type(&self) -> glib::Type {
            gtk::TreeListRow::static_type()
        }

        fn n_items(&self) -> u32 {
            self.tree.get().map_or(0, |t| t.n_items())
        }

        fn item(&self, position: u32) -> Option<glib::Object> {
            self.tree.get()?.item(position)
        }
    }

    impl SectionModelImpl for Sections {
        fn section(&self, position: u32) -> (u32, u32) {
            let n = self.n_items();
            if position >= n {
                return (n, u32::MAX);
            }
            self.spans.borrow().iter().find(|s| (s.start..s.start + s.len).contains(&position)).map_or((0, n), |s| (s.start, s.start + s.len))
        }
    }

    #[derive(Default)]
    pub struct Slice {
        pub sel: OnceCell<gtk::MultiSelection>,
        pub anchor: OnceCell<Rc<Cell<u32>>>,
        pub start: Cell<u32>,
        pub items: RefCell<Vec<glib::Object>>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for Slice {
        const NAME: &'static str = "DigitFilesSlice";
        type Type = super::Slice;
        type Interfaces = (gio::ListModel, gtk::SelectionModel);
    }

    impl ObjectImpl for Slice {}

    impl ListModelImpl for Slice {
        fn item_type(&self) -> glib::Type {
            gtk::TreeListRow::static_type()
        }

        fn n_items(&self) -> u32 {
            self.items.borrow().len() as u32
        }

        fn item(&self, position: u32) -> Option<glib::Object> {
            self.items.borrow().get(position as usize).cloned()
        }
    }

    impl Slice {
        fn sel(&self) -> &gtk::MultiSelection {
            self.sel.get().expect("a slice is made with its selection")
        }

        fn at(&self, position: u32) -> u32 {
            let at = self.start.get() + position;
            if let Some(a) = self.anchor.get() {
                a.set(at);
            }
            at
        }
    }

    // The one selection of the pane, so picking in one group lets go of what's picked in others.
    impl SelectionModelImpl for Slice {
        fn selection_in_range(&self, position: u32, n_items: u32) -> gtk::Bitset {
            let set = self.sel().selection_in_range(self.start.get() + position, n_items).copy();
            let own = gtk::Bitset::new_range(self.start.get(), self.n_items());
            set.intersect(&own);
            set.shift_left(self.start.get());
            set
        }

        fn is_selected(&self, position: u32) -> bool {
            position < self.n_items() && self.sel().is_selected(self.start.get() + position)
        }

        fn select_all(&self) -> bool {
            self.sel().select_all()
        }

        fn unselect_all(&self) -> bool {
            self.sel().unselect_all()
        }

        fn select_item(&self, position: u32, unselect_rest: bool) -> bool {
            self.sel().select_item(self.at(position), unselect_rest)
        }

        fn unselect_item(&self, position: u32) -> bool {
            self.sel().unselect_item(self.at(position))
        }

        fn select_range(&self, position: u32, n_items: u32, unselect_rest: bool) -> bool {
            self.sel().select_range(self.start.get() + position, n_items, unselect_rest)
        }

        fn unselect_range(&self, position: u32, n_items: u32) -> bool {
            self.sel().unselect_range(self.start.get() + position, n_items)
        }

        fn set_selection(&self, selected: &gtk::Bitset, mask: &gtk::Bitset) -> bool {
            let own = gtk::Bitset::new_range(0, self.n_items());
            let moved = |set: &gtk::Bitset| {
                let set = set.copy();
                set.intersect(&own);
                set.shift_right(self.start.get());
                set
            };
            self.sel().set_selection(&moved(selected), &moved(mask))
        }
    }

    pub struct Part {
        pub rank: u32,
        pub title: gtk::Label,
        pub grid: gtk::GridView,
        pub slice: super::Slice,
        /// Where the grid's top is on the page, and how tall all of it is.
        pub top: Cell<i32>,
        pub full: Cell<i32>,
    }

    #[derive(Default)]
    pub struct Page {
        pub parts: RefCell<Vec<Rc<Part>>>,
        pub scroll: OnceCell<gtk::Adjustment>,
        pub placing: Cell<bool>,
        /// Changed or scrolled since it was laid out: its items aren't yet where they will be.
        pub stale: Cell<bool>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for Page {
        const NAME: &'static str = "DigitFilesPage";
        type Type = super::Page;
        type ParentType = gtk::Widget;
    }

    impl ObjectImpl for Page {
        fn dispose(&self) {
            self.parts.take();
            while let Some(c) = self.obj().first_child() {
                c.unparent();
            }
        }
    }

    impl WidgetImpl for Page {
        fn request_mode(&self) -> gtk::SizeRequestMode {
            gtk::SizeRequestMode::HeightForWidth
        }

        fn measure(&self, orientation: gtk::Orientation, for_size: i32) -> (i32, i32, i32, i32) {
            let parts = self.parts.borrow();
            if orientation == gtk::Orientation::Horizontal {
                let (min, nat) = parts.iter().map(|p| p.grid.measure(orientation, -1)).fold((0, 0), |(a, b), m| (a.max(m.0), b.max(m.1)));
                return (min, nat, -1, -1);
            }
            let tall = parts.iter().map(|p| p.title.measure(orientation, for_size).1 + p.grid.measure(orientation, for_size).1).sum();
            (tall, tall, -1, -1)
        }

        /// A grid makes only the rows around what it shows, so one taller than the view gets
        /// just the part of its place that's in view, scrolled to match.
        fn size_allocate(&self, width: i32, _height: i32, _baseline: i32) {
            self.placing.set(true);
            let mut y = 0;
            for p in self.parts.borrow().iter() {
                let title = p.title.measure(gtk::Orientation::Vertical, width).1;
                p.title.size_allocate(&gtk::Allocation::new(0, y, width, title), -1);
                y += title;
                p.top.set(y);
                p.full.set(p.grid.measure(gtk::Orientation::Vertical, width).1);
                let (off, tall) = self.window(p);
                p.grid.size_allocate(&gtk::Allocation::new(0, y + off, width, tall), -1);
                if let Some(v) = p.grid.vadjustment().filter(|v| (v.value() - off as f64).abs() > 0.5) {
                    v.set_value(off as f64);
                }
                y += p.full.get();
            }
            self.placing.set(false);
            self.stale.set(false);
        }
    }

    impl Page {
        /// The part of `p`'s grid in view: how far down it, and how tall.
        fn window(&self, p: &Part) -> (i32, i32) {
            let Some(v) = self.scroll.get() else { return (0, p.full.get()) };
            super::window(v.value() as i32, v.page_size() as i32, p.top.get(), p.full.get())
        }

        /// Scrolled: the tall grids move along before they're drawn again.
        pub fn scrolled(&self) {
            if self.placing.get() {
                return;
            }
            self.placing.set(true);
            for p in self.parts.borrow().iter() {
                let (off, _) = self.window(p);
                if let Some(v) = p.grid.vadjustment().filter(|v| (v.value() - off as f64).abs() > 0.5) {
                    v.set_value(off as f64);
                }
            }
            self.placing.set(false);
            self.stale.set(true);
            self.obj().queue_allocate();
        }
    }
}

/// Which `(offset, height)` of a grid `full` tall at `top` shows in a view `tall` high, scrolled
/// to `at`. One that fits is placed whole.
fn window(at: i32, tall: i32, top: i32, full: i32) -> (i32, i32) {
    if tall <= 0 || full <= tall {
        return (0, full);
    }
    ((at - top).clamp(0, full - tall), tall)
}

glib::wrapper! {
    /// The rows of the views, in sections by date.
    pub struct Sections(ObjectSubclass<imp::Sections>) @implements gio::ListModel, gtk::SectionModel;
}

impl Sections {
    pub fn new(tree: &gtk::TreeListModel, dates: Rc<Dates>) -> Self {
        let s: Self = glib::Object::new();
        let _ = s.imp().tree.set(tree.clone());
        let _ = s.imp().dates.set(dates);
        s.count();
        let weak = s.downgrade();
        tree.connect_items_changed(move |_, at, removed, added| {
            let Some(s) = weak.upgrade() else { return };
            s.count();
            s.items_changed(at, removed, added);
            s.tell();
        });
        s
    }

    fn dates(&self) -> &Dates {
        self.imp().dates.get().expect("sections are made with their dates")
    }

    fn count(&self) {
        let mut spans: Vec<Span> = Vec::new();
        if self.dates().by().is_some() {
            for i in 0..self.n_items() {
                let Some(row) = self.item(i).and_downcast::<gtk::TreeListRow>() else { continue };
                // What a folder opened in place holds stays with the folder.
                let rank = match (row.depth(), spans.last()) {
                    (1.., Some(s)) => s.rank,
                    _ => row.item().and_downcast::<gio::FileInfo>().map_or(0, |i| self.dates().rank(&i)),
                };
                match spans.last_mut().filter(|s| s.rank == rank) {
                    Some(s) => s.len += 1,
                    None => spans.push(Span { rank, start: i, len: 1 }),
                }
            }
        }
        *self.imp().spans.borrow_mut() = spans;
    }

    fn tell(&self) {
        let n = self.n_items();
        if n > 0 && self.dates().by().is_some() {
            self.sections_changed(0, n);
        }
    }

    pub fn spans(&self) -> Vec<Span> {
        self.imp().spans.borrow().clone()
    }

    /// The groups are others now, for the same rows.
    pub fn regroup(&self) {
        self.count();
        let n = self.n_items();
        if n > 0 {
            self.sections_changed(0, n);
        }
    }

    pub fn title_at(&self, position: u32) -> String {
        let rank = self.imp().spans.borrow().iter().find(|s| (s.start..s.start + s.len).contains(&position)).map(|s| s.rank);
        rank.map_or_else(String::new, |r| self.dates().title(r))
    }
}

glib::wrapper! {
    /// One group's items, with the selection of the whole pane.
    pub struct Slice(ObjectSubclass<imp::Slice>) @implements gio::ListModel, gtk::SelectionModel;
}

impl Slice {
    fn new(sel: &gtk::MultiSelection, anchor: &Rc<Cell<u32>>) -> Self {
        let s: Self = glib::Object::new();
        let _ = s.imp().sel.set(sel.clone());
        let _ = s.imp().anchor.set(anchor.clone());
        let weak = s.downgrade();
        sel.connect_selection_changed(move |_, at, n| {
            let Some(s) = weak.upgrade() else { return };
            let (start, len) = (s.start(), s.n_items());
            let (from, to) = (at.max(start), (at + n).min(start + len));
            if from < to {
                s.selection_changed(from - start, to - from);
            }
        });
        s
    }

    /// Where its first item is among all of the pane's.
    pub fn start(&self) -> u32 {
        self.imp().start.get()
    }

    /// Takes its items afresh, without telling: how they changed, for [`Slice::items_changed`].
    fn take(&self, start: u32, len: u32) -> (u32, u32, u32) {
        let imp = self.imp();
        let sel = imp.sel.get().expect("a slice is made with its selection");
        let new: Vec<glib::Object> = (start..start + len).filter_map(|i| sel.item(i)).collect();
        imp.start.set(start);
        let old = imp.items.replace(new);
        let new = imp.items.borrow();
        let same = old.iter().zip(new.iter()).take_while(|(a, b)| a == b).count();
        let tail = old[same..].iter().rev().zip(new[same..].iter().rev()).take_while(|(a, b)| a == b).count();
        (same as u32, (old.len() - same - tail) as u32, (new.len() - same - tail) as u32)
    }
}

glib::wrapper! {
    /// The icon view of a grouped folder: a title and a grid for each group, down one page.
    pub struct Page(ObjectSubclass<imp::Page>)
        @extends gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl Page {
    /// A page scrolled by `scroll`.
    pub fn new(scroll: &gtk::Adjustment) -> Self {
        let p: Self = glib::Object::new();
        let _ = p.imp().scroll.set(scroll.clone());
        let weak = p.downgrade();
        let follow = move |_: &gtk::Adjustment| {
            if let Some(p) = weak.upgrade() {
                p.imp().scrolled();
            }
        };
        scroll.connect_value_changed(follow.clone());
        scroll.connect_page_size_notify(follow);
        p
    }

    pub fn grids(&self) -> Vec<gtk::GridView> {
        self.imp().parts.borrow().iter().map(|p| p.grid.clone()).collect()
    }

    /// The groups' items change along with the rows, so a place on the page means the same row
    /// as in the selection. Groups come and go in [`Page::fill`], outside the models' signals.
    pub fn follow(&self, spans: &[Span]) {
        let parts = self.imp().parts.borrow().clone();
        let changes: Vec<_> = parts.iter().map(|p| {
            let s = spans.iter().find(|s| s.rank == p.rank);
            (p, s.map_or_else(|| p.slice.take(0, 0), |s| p.slice.take(s.start, s.len)))
        }).collect();
        if changes.iter().any(|(_, (_, removed, added))| removed + added > 0) {
            self.imp().stale.set(true);
            self.queue_resize();
        }
        // Told only once all of them are right.
        for (p, (at, removed, added)) in changes {
            if removed + added > 0 {
                p.slice.items_changed(at, removed, added);
            }
        }
    }

    /// Shows `spans`: a grid from `make` for each new one, and none for those that are gone.
    pub fn fill(&self, spans: &[Span], sel: &gtk::MultiSelection, anchor: &Rc<Cell<u32>>, title: impl Fn(u32) -> String, make: impl Fn(&Slice) -> gtk::GridView) {
        let old = self.imp().parts.take();
        if !old.iter().map(|p| p.rank).eq(spans.iter().map(|s| s.rank)) {
            self.imp().stale.set(true);
            self.queue_resize();
        }
        let mut parts = Vec::with_capacity(spans.len());
        for s in spans {
            if let Some(p) = old.iter().find(|p| p.rank == s.rank) {
                p.title.set_text(&title(s.rank));
                parts.push(p.clone());
                continue;
            }
            let slice = Slice::new(sel, anchor);
            slice.take(s.start, s.len);
            let label = kit::ui::text(&title(s.rank), "group-title");
            label.set_xalign(0.0);
            let grid = make(&slice);
            grid.set_vadjustment(Some(&gtk::Adjustment::default()));
            label.set_parent(self);
            grid.set_parent(self);
            let part = Rc::new(imp::Part { rank: s.rank, title: label, grid, slice, top: Cell::new(0), full: Cell::new(0) });
            // A tall grid that scrolls itself, to show the item in focus, takes the page along.
            if let Some(v) = part.grid.vadjustment() {
                let (page, part) = (self.downgrade(), Rc::downgrade(&part));
                v.connect_value_changed(move |v| {
                    let (Some(page), Some(part)) = (page.upgrade(), part.upgrade()) else { return };
                    let scroll = page.imp().scroll.get().filter(|s| part.full.get() > s.page_size() as i32);
                    if let Some(scroll) = scroll.filter(|_| !page.imp().placing.get()) {
                        scroll.set_value(part.top.get() as f64 + v.value());
                    }
                });
            }
            parts.push(part);
        }
        for p in old.iter().filter(|p| !parts.iter().any(|q| Rc::ptr_eq(p, q))) {
            p.grid.set_model(None::<&gtk::SelectionModel>);
            p.title.unparent();
            p.grid.unparent();
        }
        // Tab goes down the page.
        for w in parts.windows(2) {
            w[1].title.insert_after(self, Some(&w[0].grid));
            w[1].grid.insert_after(self, Some(&w[1].title));
        }
        if let Some(p) = parts.first() {
            p.grid.insert_after(self, None::<&gtk::Widget>);
            p.title.insert_after(self, None::<&gtk::Widget>);
        }
        *self.imp().parts.borrow_mut() = parts;
        self.follow(spans);
    }

    /// Whether its items are where they show.
    pub fn placed(&self) -> bool {
        !self.imp().stale.get()
    }

    /// Scrolls to about where row `pos` is, with `columns` in a row.
    pub fn aim(&self, pos: u32, columns: u32) {
        let Some(v) = self.imp().scroll.get() else { return };
        let parts = self.imp().parts.borrow().clone();
        let Some(p) = parts.iter().find(|p| (p.slice.start()..p.slice.start() + p.slice.n_items()).contains(&pos)) else { return };
        let (row, rows) = ((pos - p.slice.start()) / columns, p.slice.n_items().div_ceil(columns));
        let y = p.full.get() as f64 * (row as f64 + 0.5) / rows as f64;
        v.set_value(p.top.get() as f64 + y - v.page_size() / 2.0);
    }

    /// The grid holding row `pos`, and where in it that is.
    pub fn grid_at(&self, pos: u32) -> Option<(gtk::GridView, u32)> {
        self.imp().parts.borrow().iter().find(|p| (p.slice.start()..p.slice.start() + p.slice.n_items()).contains(&pos)).map(|p| (p.grid.clone(), pos - p.slice.start()))
    }

    /// Brings `child`, an item on the page, into view.
    pub fn show(&self, child: &gtk::Widget) {
        let (Some(b), Some(v)) = (child.compute_bounds(self), self.imp().scroll.get()) else { return };
        // The first row of a group comes with its title.
        let title = self.imp().parts.borrow().iter().find(|p| (0..40).contains(&(b.y() as i32 - p.top.get()))).map(|p| p.top.get() - p.title.height());
        let (top, bottom) = (title.map_or(b.y() as f64 - 12.0, f64::from), (b.y() + b.height()) as f64 + 12.0);
        v.set_value(v.value().min(top).max(bottom - v.page_size()));
    }
}

/// Where an arrow key goes from row `pos` in grids `columns` wide.
pub fn step(spans: &[Span], columns: u32, pos: u32, key: gtk::gdk::Key) -> Option<u32> {
    use gtk::gdk::Key;
    let columns = columns.max(1);
    let k = spans.iter().position(|s| (s.start..s.start + s.len).contains(&pos))?;
    let (s, at) = (spans[k], pos - spans[k].start);
    let column = at % columns;
    let to = match key {
        Key::Left => pos.checked_sub(1)?,
        Key::Right => Some(pos + 1).filter(|p| spans.last().is_some_and(|l| *p < l.start + l.len))?,
        Key::Home => 0,
        Key::End => spans.last().map(|l| l.start + l.len - 1)?,
        Key::Down if at / columns < (s.len - 1) / columns => s.start + (at + columns).min(s.len - 1),
        Key::Down => spans.get(k + 1).map(|n| n.start + column.min(n.len - 1))?,
        Key::Up if at >= columns => pos - columns,
        Key::Up => {
            let b = spans[k.checked_sub(1)?];
            b.start + ((b.len - 1) / columns * columns + column).min(b.len - 1)
        }
        _ => return None,
    };
    Some(to)
}

#[cfg(test)]
mod tests {
    use super::*;
    use gtk::gdk::Key;

    fn day(y: i32, m: i32, d: i32, h: i32) -> glib::DateTime {
        glib::DateTime::from_local(y, m, d, h, 0, 0.0).unwrap()
    }

    fn group(now: &glib::DateTime, t: &glib::DateTime) -> String {
        let c = calendar(now);
        c.get(c.partition_point(|s| s.0 > t.to_unix())).map_or("none".into(), |s| s.1.clone())
    }

    #[test]
    fn each_date_has_the_group_of_the_day_it_is_seen_on() {
        // A Wednesday.
        let now = day(2026, 12, 30, 15);
        for (t, title) in [
            (day(2027, 1, 5, 0), "Today"),
            (day(2026, 12, 30, 0), "Today"),
            (day(2026, 12, 29, 23), "Yesterday"),
            (day(2026, 12, 29, 0), "Yesterday"),
            (day(2026, 12, 28, 0), "Earlier This Week"),
            (day(2026, 12, 27, 23), "Last Week"),
            (day(2026, 12, 21, 0), "Last Week"),
            (day(2026, 12, 20, 23), "Earlier This Month"),
            (day(2026, 12, 1, 0), "Earlier This Month"),
            (day(2026, 11, 30, 23), "November 2026"),
            (day(2026, 1, 1, 0), "January 2026"),
            (day(2025, 12, 31, 23), "2025"),
            (day(1999, 6, 1, 0), "1999"),
        ] {
            assert_eq!(group(&now, &t), title, "{}", t.format_iso8601().unwrap());
        }
    }

    #[test]
    fn groups_that_would_be_empty_that_day_are_left_out() {
        // On a Monday yesterday was last week; on a Tuesday the week began yesterday.
        let monday = day(2026, 12, 28, 9);
        assert_eq!(group(&monday, &day(2026, 12, 27, 9)), "Yesterday");
        assert_eq!(group(&monday, &day(2026, 12, 26, 9)), "Last Week");
        assert!(!calendar(&day(2026, 12, 29, 9)).iter().any(|s| s.1 == "Earlier This Week"));
        // Early in the new year, last week reaches into December.
        let new_year = day(2027, 1, 2, 9);
        assert_eq!(group(&new_year, &day(2027, 1, 1, 0)), "Yesterday");
        assert_eq!(group(&new_year, &day(2026, 12, 31, 12)), "Earlier This Week");
        assert_eq!(group(&new_year, &day(2026, 12, 22, 12)), "Last Week");
        assert_eq!(group(&new_year, &day(2026, 12, 5, 12)), "December 2026");
        assert_eq!(group(&new_year, &day(2026, 1, 9, 12)), "2026");
        for now in [monday, new_year] {
            assert!(calendar(&now).windows(2).all(|w| w[0].0 > w[1].0), "newest first");
        }
    }

    #[test]
    fn arrival_groups_downloads_and_falls_back_to_the_modified_date() {
        let now = glib::DateTime::now_local().unwrap().to_unix() as u64;
        let info = |created: u64, modified: u64| {
            let i = gio::FileInfo::new();
            i.set_attribute_uint64("time::created", created);
            i.set_attribute_uint64("time::modified", modified);
            i
        };
        let dates = Dates::default();
        assert_eq!(dates.rank(&info(now, now)), 0);
        dates.set(Some(By::Arrived));
        let title = |i: &gio::FileInfo| dates.title(dates.rank(i));
        let old = 1_000_000_000;
        assert_eq!(title(&info(now, old)), "Today");
        assert_eq!(title(&info(0, old)), "2001");
        assert_eq!(title(&info(0, 0)), "Unknown Date");
        dates.set(Some(By::Modified));
        assert_eq!(title(&info(now, old)), "2001");
    }

    #[test]
    fn arrow_keys_cross_from_group_to_group() {
        // Four wide: [0 1 2 3 / 4 5] [6] [7 8 9 10 / 11 12 13]
        let spans: Vec<Span> = [(0, 6), (6, 1), (7, 7)].iter().enumerate().map(|(i, (start, len))| Span { rank: i as u32, start: *start, len: *len }).collect();
        let go = |pos, key| step(&spans, 4, pos, key);
        assert_eq!([go(5, Key::Right), go(6, Key::Left), go(13, Key::Right), go(0, Key::Left)], [Some(6), Some(5), None, None]);
        assert_eq!([go(1, Key::Down), go(3, Key::Down), go(5, Key::Down), go(6, Key::Down)], [Some(5), Some(5), Some(6), Some(7)]);
        assert_eq!([go(11, Key::Up), go(9, Key::Up), go(6, Key::Up), go(2, Key::Up)], [Some(7), Some(6), Some(4), None]);
        assert_eq!([go(3, Key::End), go(9, Key::Home), go(9, Key::a)], [Some(13), Some(0), None]);
    }

    #[test]
    fn a_tall_grid_shows_only_the_part_in_view() {
        assert_eq!(window(500, 600, 40, 300), (0, 300));
        assert_eq!(window(0, 600, 40, 5000), (0, 600));
        assert_eq!(window(1040, 600, 40, 5000), (1000, 600));
        assert_eq!(window(9000, 600, 40, 5000), (4400, 600));
        assert_eq!(window(9000, 0, 40, 5000), (0, 5000));
    }
}
