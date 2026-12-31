//! Rows that are put in order by dragging them. The one that's held follows the pointer above
//! the others, which make room where it would land.

use gtk::{gdk, glib, prelude::*, subclass::prelude::*};
use kit::motion::{EMPHASIZED_DECEL, Tween};
use std::cell::{Cell, RefCell};

const GAP: f64 = 2.0;
/// A press that moves further than this drags the row.
const SLOP: f64 = 4.0;
const MOVE_MS: i64 = 240;

/// Told when a row has been put elsewhere; says whether it may stay there.
type Moved = Box<dyn Fn() -> bool>;

struct Item {
    row: gtk::Widget,
    /// How far it is from its place, while it's on its way there.
    off: Tween,
}

mod imp {
    use super::*;

    #[derive(Default)]
    pub struct Sorter {
        pub(super) items: RefCell<Vec<Item>>,
        pub(super) moved: RefCell<Option<Moved>>,
        /// The row a press is on, with its top as it began.
        pub(super) pressed: RefCell<Option<(gtk::Widget, f64)>>,
        /// The dragged row's top, and the order to go back to.
        pub(super) held: Cell<Option<f64>>,
        pub(super) before: RefCell<Vec<gtk::Widget>>,
        /// Drawn over the others until it's in its place.
        pub(super) top: RefCell<Option<gtk::Widget>>,
        pub(super) ticking: Cell<bool>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for Sorter {
        const NAME: &'static str = "DigitSorter";
        type Type = super::Sorter;
        type ParentType = gtk::Widget;

        fn class_init(klass: &mut Self::Class) {
            klass.set_css_name("digit-sorter");
        }
    }

    impl ObjectImpl for Sorter {
        fn constructed(&self) {
            self.parent_constructed();
            let me = self.obj();
            let drag = gtk::GestureDrag::new();
            drag.set_button(gdk::BUTTON_PRIMARY);
            let weak = me.downgrade();
            drag.connect_drag_begin(move |_, x, y| if let Some(s) = weak.upgrade() { s.press(x, y); });
            let weak = me.downgrade();
            drag.connect_drag_update(move |g, _, y| {
                if weak.upgrade().is_some_and(|s| s.drag(y)) { g.set_state(gtk::EventSequenceState::Claimed); }
            });
            let weak = me.downgrade();
            drag.connect_drag_end(move |_, _, _| if let Some(s) = weak.upgrade() { s.drop_held(true); });
            let weak = me.downgrade();
            drag.connect_cancel(move |_, _| if let Some(s) = weak.upgrade() { s.drop_held(false); });
            me.add_controller(drag);
            let keys = gtk::EventControllerKey::new();
            let weak = me.downgrade();
            keys.connect_key_pressed(move |_, key, _, mods| {
                let by = match key { gdk::Key::Up | gdk::Key::KP_Up => -1, gdk::Key::Down | gdk::Key::KP_Down => 1, _ => return glib::Propagation::Proceed };
                if !mods.contains(gdk::ModifierType::ALT_MASK) { return glib::Propagation::Proceed; }
                if let Some(s) = weak.upgrade() { s.nudge(by); }
                glib::Propagation::Stop
            });
            me.add_controller(keys);
        }

        fn dispose(&self) {
            while let Some(child) = self.obj().first_child() { child.unparent(); }
        }
    }

    impl WidgetImpl for Sorter {
        fn request_mode(&self) -> gtk::SizeRequestMode {
            gtk::SizeRequestMode::HeightForWidth
        }

        fn measure(&self, orientation: gtk::Orientation, for_size: i32) -> (i32, i32, i32, i32) {
            let items = self.items.borrow();
            if orientation == gtk::Orientation::Horizontal {
                let (min, natural) = items.iter().fold((0, 0), |(min, natural), i| {
                    let (m, n, ..) = i.row.measure(orientation, -1);
                    (min.max(m), natural.max(n))
                });
                return (min, natural, -1, -1);
            }
            let heights: i32 = items.iter().map(|i| i.row.measure(orientation, for_size).1).sum();
            let all = heights + GAP as i32 * (items.len() as i32 - 1).max(0);
            (all, all, -1, -1)
        }

        fn size_allocate(&self, width: i32, _: i32, _: i32) {
            let (now, held, top) = (glib::monotonic_time(), self.held.get(), self.top.borrow());
            let mut y = 0.0;
            for item in self.items.borrow().iter() {
                let height = item.row.measure(gtk::Orientation::Vertical, width).1;
                let at = held.filter(|_| top.as_ref() == Some(&item.row)).unwrap_or(y + item.off.value(now));
                // Whole pixels keep the words sharp.
                let at = gtk::graphene::Point::new(0.0, at.round() as f32);
                item.row.allocate(width, height, -1, Some(gtk::gsk::Transform::new().translate(&at)));
                y += f64::from(height) + GAP;
            }
        }

        fn snapshot(&self, snapshot: &gtk::Snapshot) {
            let (me, top) = (self.obj(), self.top.borrow());
            for item in self.items.borrow().iter().filter(|i| top.as_ref() != Some(&i.row)) { me.snapshot_child(&item.row, snapshot); }
            if let Some(row) = top.as_ref().filter(|r| r.parent().is_some()) { me.snapshot_child(row, snapshot); }
        }

        fn unmap(&self) {
            self.parent_unmap();
            self.obj().drop_held(false);
            for item in self.items.borrow_mut().iter_mut() { item.off.set(0.0); }
            self.top.take();
        }
    }
}

glib::wrapper! {
    pub struct Sorter(ObjectSubclass<imp::Sorter>)
        @extends gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

/// How many of the other rows are above one held at `y`: those it's more than halfway past.
fn above(others: &[f64], y: f64) -> usize {
    let mut top = 0.0;
    others.iter().take_while(|h| {
        let past = y > top + **h / 2.0;
        top += **h + GAP;
        past
    }).count()
}

impl Sorter {
    pub fn new(moved: impl Fn() -> bool + 'static) -> Self {
        let sorter: Self = glib::Object::new();
        sorter.imp().moved.replace(Some(Box::new(moved)));
        sorter
    }

    /// Shows `rows` instead of the ones there are.
    pub fn put(&self, rows: Vec<gtk::Box>) {
        let me = self.imp();
        me.pressed.take();
        me.held.set(None);
        me.top.take();
        for item in me.items.take() { item.row.unparent(); }
        for row in &rows { row.set_parent(self); }
        me.items.replace(rows.into_iter().map(|row| Item { row: row.upcast(), off: Tween::still(0.0) }).collect());
        self.set_cursor(None);
        self.queue_resize();
    }

    /// The rows from the top down.
    pub fn rows(&self) -> Vec<gtk::Widget> {
        self.imp().items.borrow().iter().map(|i| i.row.clone()).collect()
    }

    fn heights(&self) -> Vec<f64> {
        self.imp().items.borrow().iter().map(|i| f64::from(i.row.measure(gtk::Orientation::Vertical, self.width()).1)).collect()
    }

    /// Where each row's place is.
    fn places(&self) -> Vec<f64> {
        self.heights().iter().scan(0.0, |y, h| { let at = *y; *y += h + GAP; Some(at) }).collect()
    }

    fn press(&self, x: f64, y: f64) {
        let me = self.imp();
        me.pressed.take();
        let on = self.pick(x, y, gtk::PickFlags::DEFAULT);
        // Its buttons keep their own presses.
        if on.is_some_and(|w| w.is::<gtk::Button>() || w.ancestor(gtk::Button::static_type()).is_some()) || self.rows().len() < 2 { return; }
        let now = glib::monotonic_time();
        let found = me.items.borrow().iter().zip(self.places()).zip(self.heights()).find_map(|((item, place), height)| {
            let top = place + item.off.value(now);
            (top..top + height).contains(&y).then(|| (item.row.clone(), top))
        });
        me.pressed.replace(found);
    }

    /// Follows the pointer, `by` from where the press began; whether a row is held.
    fn drag(&self, by: f64) -> bool {
        let me = self.imp();
        let Some((row, from)) = me.pressed.borrow().clone() else { return false };
        if me.held.get().is_none() {
            if by.abs() <= SLOP { return false; }
            me.before.replace(self.rows());
            if let Some(last) = me.top.replace(Some(row.clone())) { last.remove_css_class("held"); }
            row.add_css_class("held");
            self.set_cursor_from_name(Some("grabbing"));
        }
        let heights = self.heights();
        let mut order = self.rows();
        let Some(i) = order.iter().position(|r| *r == row) else { return false };
        let room = heights.iter().sum::<f64>() + GAP * (heights.len() - 1) as f64 - heights[i];
        let y = (from + by).clamp(0.0, room.max(0.0));
        me.held.set(Some(y));
        let others: Vec<f64> = heights.iter().enumerate().filter(|(n, _)| *n != i).map(|(_, h)| *h).collect();
        let to = above(&others, y);
        if to != i {
            let row = order.remove(i);
            order.insert(to, row);
            self.arrange(&order);
        }
        self.queue_allocate();
        true
    }

    /// Lets the held row go where it is, or back where it was.
    fn drop_held(&self, keep: bool) {
        let me = self.imp();
        let row = me.pressed.take();
        let Some(y) = me.held.take() else { return };
        let before = me.before.take();
        self.set_cursor(None);
        let places = self.places();
        if let Some((row, _)) = row {
            row.remove_css_class("held");
            // It goes on from where it was let go.
            if let Some((item, place)) = me.items.borrow_mut().iter_mut().zip(places).find(|(i, _)| i.row == row) { item.off.set(y - place); }
        }
        self.finish(before, keep);
    }

    /// Moves the row the keyboard is in by one.
    fn nudge(&self, by: isize) {
        let mut order = self.rows();
        let before = order.clone();
        let Some(i) = order.iter().position(|r| r.focus_child().is_some()) else { return };
        let Some(to) = i.checked_add_signed(by).filter(|to| *to < order.len()) else { return };
        order.swap(i, to);
        self.arrange(&order);
        self.finish(before, true);
    }

    fn finish(&self, before: Vec<gtk::Widget>, keep: bool) {
        let changed = self.rows() != before;
        if changed && !(keep && self.imp().moved.borrow().as_ref().is_some_and(|f| f())) { self.arrange(&before); }
        self.settle();
    }

    /// Puts the rows in `order`, each on its way from where it is.
    fn arrange(&self, order: &[gtk::Widget]) {
        let (me, now) = (self.imp(), glib::monotonic_time());
        let was: Vec<f64> = me.items.borrow().iter().zip(self.places()).map(|(i, place)| place + i.off.value(now)).collect();
        let mut items: Vec<(Item, f64)> = me.items.take().into_iter().zip(was).collect();
        items.sort_by_key(|(i, _)| order.iter().position(|r| *r == i.row));
        let (items, was): (Vec<Item>, Vec<f64>) = items.into_iter().unzip();
        me.items.replace(items);
        let places = self.places();
        for ((item, was), place) in me.items.borrow_mut().iter_mut().zip(was).zip(places) {
            if (was - place).abs() > 0.5 { item.off.set(was - place); }
        }
        // The keyboard and screen readers go by the order of the children.
        let mut last: Option<gtk::Widget> = None;
        for row in order {
            row.insert_after(self, last.as_ref());
            last = Some(row.clone());
        }
        self.settle();
    }

    /// Sends every row that's off its place there.
    fn settle(&self) {
        let (me, now) = (self.imp(), glib::monotonic_time());
        for item in me.items.borrow_mut().iter_mut() {
            if item.off.target() != 0.0 { if self.is_mapped() { item.off.go(0.0, now, MOVE_MS, EMPHASIZED_DECEL) } else { item.off.set(0.0) } }
        }
        self.queue_allocate();
        if me.ticking.replace(true) { return; }
        self.add_tick_callback(|s, _| {
            let (me, now) = (s.imp(), glib::monotonic_time());
            s.queue_allocate();
            if !me.items.borrow().iter().all(|i| i.off.settled(now)) { return glib::ControlFlow::Continue; }
            if me.held.get().is_none() { me.top.take(); }
            s.queue_draw();
            me.ticking.set(false);
            glib::ControlFlow::Break
        });
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::rc::Rc;

    #[test]
    fn a_held_row_lands_past_the_middle_of_its_neighbours() {
        assert_eq!([0.0, 25.0, 26.0, 77.0, 78.0, 104.0].map(|y| above(&[50.0, 50.0], y)), [0, 0, 1, 1, 2, 2]);
        assert_eq!(above(&[], 10.0), 0);
        assert_eq!([20.0, 21.0, 91.0, 93.0].map(|y| above(&[40.0, 100.0], y)), [0, 1, 1, 2]);
    }

    /// Run with the other GTK checks, on their thread.
    pub(crate) fn rows_are_put_in_order_by_dragging() {
        let takes = Rc::new(Cell::new(true));
        let told = Rc::new(Cell::new(0));
        let (t, n) = (takes.clone(), told.clone());
        let sorter = Sorter::new(move || { n.set(n.get() + 1); t.get() });
        let rows: Vec<gtk::Box> = ["a", "b", "c"].iter().map(|name| {
            let row = gtk::Box::new(gtk::Orientation::Horizontal, 0);
            row.set_size_request(200, 50);
            row.set_widget_name(name);
            row
        }).collect();
        let button = gtk::Button::new();
        rows[0].append(&button);
        sorter.put(rows);
        assert_eq!(sorter.measure(gtk::Orientation::Vertical, 200).1, 154);
        let order = || sorter.rows().iter().map(|r| r.widget_name().to_string()).collect::<String>();
        let move_row = |from: f64, by: &[f64], keep: bool| {
            sorter.imp().pressed.replace(sorter.rows().into_iter().zip(sorter.places()).find(|(_, y)| (*y..*y + 50.0).contains(&from)));
            for y in by { sorter.drag(*y); }
            sorter.drop_held(keep);
            order()
        };
        assert_eq!(move_row(110.0, &[-2.0], true), "abc", "a press isn't a drag");
        assert_eq!(told.get(), 0);
        assert_eq!(move_row(110.0, &[-10.0, -300.0], true), "cab");
        assert_eq!(told.get(), 1);
        assert_eq!(move_row(10.0, &[90.0, 3.0], true), "cab", "taken back where it was");
        assert_eq!(move_row(10.0, &[90.0], false), "cab", "a cancelled drag changes nothing");
        assert_eq!(told.get(), 1);
        takes.set(false);
        assert_eq!(move_row(10.0, &[300.0], true), "cab", "refused, it goes back");
        assert_eq!(told.get(), 2);
        let mut child = sorter.first_child();
        let mut children = String::new();
        while let Some(c) = child { children += &c.widget_name(); child = c.next_sibling(); }
        assert_eq!(children, "cab");
        assert!(sorter.rows().iter().all(|r| !r.has_css_class("held")));
    }
}
