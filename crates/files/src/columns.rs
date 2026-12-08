//! The column view's pieces: a column listing a folder with the way down picked out, the row
//! each column shows, and the preview of a picked file at the end.

use crate::pane::{icon_for, is_dir, kind, size_text, target_of, when, ATTRS};
use gtk::{gio, glib, pango, prelude::*};
use std::cell::{Cell, RefCell};
use std::rc::Rc;

/// A column's width at first, and the range its edge drags in.
pub const WIDTH: i32 = 232;
pub const WIDTHS: (i32, i32) = (150, 520);
/// The strip along a column's right edge that drags its width, over the gap to the next.
const GRIP: f64 = 8.0;

/// The column inside a wrapper made by [`framed`].
fn inner(wrapper: &gtk::Widget) -> Option<gtk::Widget> {
    wrapper.downcast_ref::<gtk::Overlay>()?.child()
}

/// What a column needs to fit its longest name.
pub type Fit = Rc<dyn Fn() -> i32>;

/// The width that shows the longest name in `model` (files, or rows standing for them) whole,
/// with its icon of `px` and the row's room around them.
pub fn fit(model: gio::ListModel, view: &impl IsA<gtk::Widget>, px: Rc<Cell<i32>>) -> Fit {
    let view = view.as_ref().downgrade();
    Rc::new(move || {
        let Some(view) = view.upgrade() else { return WIDTH };
        let longest = (0..model.n_items())
            .filter_map(|i| {
                let o = model.item(i)?;
                o.downcast_ref::<gtk::TreeListRow>().and_then(|r| r.item()).unwrap_or(o).downcast::<gio::FileInfo>().ok()
            })
            .map(|info| view.create_pango_layout(Some(&info.display_name())).pixel_size().0)
            .max()
            .unwrap_or(0);
        // The row's margins and padding, the gaps between icon, name and chevron, the chevron.
        (longest + px.get() + 72).clamp(WIDTHS.0, WIDTHS.1)
    })
}

/// Wraps `col`, `width` wide, so its right edge drags its width; with Alt held, every
/// column's. `done` hears the width a drag ended on. A double click on the edge fits the
/// column to its longest name by `fit`, with Alt every column.
pub fn framed(col: &impl IsA<gtk::Widget>, width: i32, fit: Option<Fit>, done: impl Fn(i32) + 'static) -> gtk::Overlay {
    let col = col.as_ref();
    col.set_size_request(width, -1);
    col.add_css_class("miller-col");
    let wrapper = gtk::Overlay::new();
    wrapper.set_child(Some(col));
    let grip = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    grip.set_size_request(GRIP as i32, -1);
    grip.set_halign(gtk::Align::End);
    grip.set_cursor_from_name(Some("col-resize"));
    wrapper.add_overlay(&grip);
    // Measured on the wrapper, whose left edge holds still while the right one moves.
    let drag = gtk::GestureDrag::new();
    let start: Rc<Cell<Option<i32>>> = Rc::default();
    let (at, w) = (start.clone(), wrapper.downgrade());
    drag.connect_drag_begin(move |g, x, _| {
        let Some(wrapper) = w.upgrade() else { return };
        if x < wrapper.width() as f64 - GRIP {
            at.set(None);
            g.set_state(gtk::EventSequenceState::Denied);
            return;
        }
        g.set_state(gtk::EventSequenceState::Claimed);
        at.set(inner(wrapper.upcast_ref()).map(|c| c.width()));
    });
    let (at, w) = (start.clone(), wrapper.downgrade());
    drag.connect_drag_update(move |g, dx, _| {
        let (Some(wrapper), Some(from)) = (w.upgrade(), at.get()) else { return };
        let width = (from + dx.round() as i32).clamp(WIDTHS.0, WIDTHS.1);
        let all = g.current_event_state().contains(gtk::gdk::ModifierType::ALT_MASK);
        let mut targets = vec![wrapper.clone().upcast::<gtk::Widget>()];
        if all && let Some(row) = wrapper.parent() {
            targets.clear();
            let mut c = row.first_child();
            while let Some(w) = c {
                c = w.next_sibling();
                targets.push(w);
            }
        }
        for t in targets {
            if let Some(col) = inner(&t) {
                col.set_size_request(width, -1);
            }
        }
    });
    let w = wrapper.downgrade();
    drag.connect_drag_end(move |_, _, _| {
        if start.take().is_none() {
            return;
        }
        if let Some(col) = w.upgrade().and_then(|w| inner(w.upcast_ref())) {
            done(col.size_request().0);
        }
    });
    wrapper.add_controller(drag);
    if let Some(fit) = fit {
        kit::tag::set(&wrapper, "digit-fit", fit);
    }
    let fits = gtk::GestureClick::new();
    let w = wrapper.downgrade();
    fits.connect_pressed(move |g, n, x, _| {
        let Some(wrapper) = w.upgrade() else { return };
        if n != 2 || x < wrapper.width() as f64 - GRIP {
            return;
        }
        g.set_state(gtk::EventSequenceState::Claimed);
        let all = g.current_event_state().contains(gtk::gdk::ModifierType::ALT_MASK);
        let mut targets = vec![wrapper.clone().upcast::<gtk::Widget>()];
        if all && let Some(row) = wrapper.parent() {
            targets.clear();
            let mut c = row.first_child();
            while let Some(w) = c {
                c = w.next_sibling();
                targets.push(w);
            }
        }
        for t in targets {
            if let (Some(fit), Some(col)) = (kit::tag::get::<Fit>(&t, "digit-fit"), inner(&t)) {
                col.set_size_request(fit(), -1);
            }
        }
    });
    wrapper.add_controller(fits);
    wrapper
}

/// A row: the icon, the name, and a chevron when it's a folder.
pub fn row(px: i32) -> gtk::Box {
    let b = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    b.add_css_class("miller-row");
    let img = gtk::Image::new();
    img.set_pixel_size(px);
    b.append(&img);
    let l = gtk::Label::new(None);
    l.set_xalign(0.0);
    l.set_hexpand(true);
    l.set_ellipsize(pango::EllipsizeMode::Middle);
    b.append(&l);
    let more = kit::ui::sym("chevron_right");
    more.add_css_class("miller-chevron");
    b.append(&more);
    b
}

/// Shows `info` in a row made by [`row`], its icon `px` across.
pub fn fill(row: &gtk::Box, info: &gio::FileInfo, px: i32) {
    kit::tag::set(row, "digit-info", info.clone());
    let Some(img) = row.first_child().and_downcast::<gtk::Image>() else { return };
    let Some(label) = img.next_sibling().and_downcast::<gtk::Label>() else { return };
    let folder = is_dir(info).then(|| target_of(info)).flatten();
    match &folder {
        Some(dir) => crate::art::set(&img, dir, px),
        None => {
            img.set_from_gicon(&icon_for(info));
            img.set_pixel_size(px);
        }
    }
    label.set_text(&info.display_name());
    // Hidden ones are faint, as in the shown folder's own column.
    row.set_opacity(if info.is_hidden() || info.is_backup() { 0.55 } else { 1.0 });
    if let Some(more) = label.next_sibling() {
        more.set_opacity(if folder.is_some() { 1.0 } else { 0.0 });
    }
}

/// The rows of every column within `within`.
fn rows(within: &gtk::Widget, out: &mut Vec<gtk::Box>) {
    let mut child = within.first_child();
    while let Some(c) = child {
        child = c.next_sibling();
        match c.downcast::<gtk::Box>() {
            Ok(b) if b.has_css_class("miller-row") => out.push(b),
            Ok(b) => rows(b.upcast_ref(), out),
            Err(c) => rows(&c, out),
        }
    }
}

/// Sizes every column's icons within `within` to `px` as they are, for a step of a resize.
pub fn resize(within: &impl IsA<gtk::Widget>, px: i32) {
    let mut out = Vec::new();
    rows(within.upcast_ref(), &mut out);
    for row in out {
        if let Some(img) = row.first_child().and_downcast::<gtk::Image>() {
            img.set_pixel_size(px);
        }
    }
}

/// Draws every row within `within` again at `px`, with artwork made for that size.
pub fn refill(within: &impl IsA<gtk::Widget>, px: i32) {
    let mut out = Vec::new();
    rows(within.upcast_ref(), &mut out);
    for row in out {
        if let Some(info) = kit::tag::get::<gio::FileInfo>(&row, "digit-info") {
            fill(&row, &info, px);
        }
    }
}

/// The folder a column made by [`column`] lists.
pub fn folder(col: &gtk::Widget) -> Option<gio::File> {
    kit::tag::get::<gio::File>(col, "digit-folder")
}

/// Picks out `mark` in a column made by [`column`], now or once it's listed.
pub fn remark(col: &gtk::Widget, mark: Option<gio::File>) {
    if let Some(remark) = kit::tag::get::<Rc<dyn Fn(Option<gio::File>)>>(col, "digit-remark") {
        remark(mark);
    }
}

/// How a column opens: what it picks out once listed, and, when it was the shown folder's own
/// column a moment ago, what that listed and how far it was scrolled, so it carries on as it was.
#[derive(Default)]
pub struct Start {
    pub mark: Option<gio::File>,
    pub seed: Option<(Vec<gio::FileInfo>, f64)>,
}

/// A column listing `dir` in the folder's own filter and order, its icons `px` across, opened
/// as `start` says. A click on an entry goes to `pick`.
pub fn column(dir: &gio::File, start: Start, (filter, order): (&gtk::CustomFilter, &gtk::MultiSorter), px: Rc<Cell<i32>>, width: i32, done: impl Fn(i32) + 'static, pick: impl Fn(gio::FileInfo) + 'static) -> gtk::Overlay {
    let Start { mark, seed } = start;
    let (listing, scrolled) = match seed {
        Some((entries, at)) => (crate::listing::Listing::seeded(ATTRS, dir, &entries), at),
        None => (crate::listing::Listing::new(ATTRS, dir), 0.0),
    };
    let filtered = gtk::FilterListModel::new(Some(listing.model().clone()), Some(filter.clone()));
    let sorted = gtk::SortListModel::new(Some(filtered), Some(order.clone()));
    let sel = gtk::SingleSelection::new(Some(sorted.clone()));
    sel.set_autoselect(false);
    sel.set_can_unselect(true);
    let pick = std::rc::Rc::new(pick);
    let factory = gtk::SignalListItemFactory::new();
    let size = px.clone();
    let size_for_fit = px.clone();
    factory.connect_setup(move |_, o| {
        let Some(item) = o.downcast_ref::<gtk::ListItem>() else { return };
        let b = row(size.get());
        let click = gtk::GestureClick::new();
        let (weak, pick) = (item.downgrade(), pick.clone());
        click.connect_released(move |g, _, _, _| {
            let Some(info) = weak.upgrade().and_then(|i| i.item()).and_downcast::<gio::FileInfo>() else { return };
            g.set_state(gtk::EventSequenceState::Claimed);
            pick(info);
        });
        b.add_controller(click);
        item.set_child(Some(&b));
    });
    factory.connect_bind(move |_, o| {
        let Some(item) = o.downcast_ref::<gtk::ListItem>() else { return };
        if let (Some(b), Some(info)) = (item.child().and_downcast::<gtk::Box>(), item.item().and_downcast::<gio::FileInfo>()) {
            fill(&b, &info, px.get());
        }
    });
    let view = gtk::ListView::new(Some(sel.clone()), Some(factory));
    view.add_css_class("miller");
    let scroll = gtk::ScrolledWindow::new();
    scroll.set_hscrollbar_policy(gtk::PolicyType::Never);
    scroll.set_child(Some(&view));
    let fits = fit(sorted.clone().upcast(), &view, size_for_fit);
    let scroll = framed(&scroll, width, Some(fits), done);
    // The way down is picked out as soon as the folder lists it, and again when it changes.
    let mark = Rc::new(RefCell::new(mark));
    // Held weakly: this runs from the model's own signal, and holding the model (or the
    // selection over it) here would keep the whole column alive after it closes.
    let place: Rc<dyn Fn()> = {
        let (weak, s, m, mark) = (view.downgrade(), sel.downgrade(), sorted.downgrade(), mark.clone());
        Rc::new(move || {
            let (Some(s), Some(m)) = (s.upgrade(), m.upgrade()) else { return };
            let want = mark.borrow().clone();
            let pos = match want {
                Some(want) => match (0..m.n_items()).find(|&i| m.item(i).and_downcast::<gio::FileInfo>().and_then(|i| crate::pane::file_of(&i)).is_some_and(|f| f.equal(&want))) {
                    Some(pos) => pos,
                    None => return,
                },
                None => gtk::INVALID_LIST_POSITION,
            };
            if s.selected() == pos {
                return;
            }
            // Not from inside the model's signal, where moving a list upsets GTK.
            let (weak, s) = (weak.clone(), s.clone());
            glib::idle_add_local_once(move || {
                s.set_selected(pos);
                if let Some(view) = weak.upgrade().filter(|_| pos != gtk::INVALID_LIST_POSITION) {
                    view.scroll_to(pos, gtk::ListScrollFlags::empty(), None);
                }
            });
        })
    };
    let p = place.clone();
    sorted.connect_items_changed(move |_, _, _, _| p());
    // Already listed when it came with what it showed: picked out now.
    place();
    // Back where it was scrolled, once it's laid out tall enough to be.
    if scrolled > 0.0 {
        let adj = view.vadjustment().unwrap_or_default();
        let done = Rc::new(Cell::new(false));
        adj.connect_changed(move |adj| {
            if done.get() || adj.upper() - adj.page_size() < scrolled {
                return;
            }
            done.set(true);
            let adj = adj.downgrade();
            glib::idle_add_local_once(move || {
                if let Some(adj) = adj.upgrade() {
                    adj.set_value(scrolled);
                }
            });
        });
    }
    let remark: Rc<dyn Fn(Option<gio::File>)> = Rc::new(move |to| {
        *mark.borrow_mut() = to;
        place();
    });
    kit::tag::set(&scroll, "digit-remark", remark);
    kit::tag::set(&scroll, "digit-folder", dir.clone());
    // The listing lives as long as its column.
    kit::tag::set(&scroll, "digit-listing", listing);
    scroll
}

/// What a picked file is, at the end of the columns: its picture, name and details.
pub fn preview(info: &gio::FileInfo, width: i32, done: impl Fn(i32) + 'static) -> gtk::Overlay {
    let b = gtk::Box::new(gtk::Orientation::Vertical, 6);
    b.add_css_class("miller-preview");
    b.set_valign(gtk::Align::Start);
    let img = gtk::Image::new();
    img.set_pixel_size(128);
    img.set_from_gicon(&icon_for(info));
    img.set_halign(gtk::Align::Center);
    img.set_margin_bottom(6);
    crate::thumbs::load(&img, info, 128);
    b.append(&img);
    let name = kit::ui::text(&info.display_name(), "miller-name");
    name.set_wrap(true);
    name.set_wrap_mode(pango::WrapMode::WordChar);
    name.set_justify(gtk::Justification::Center);
    name.set_max_width_chars(24);
    name.set_halign(gtk::Align::Center);
    b.append(&name);
    let mut details = vec![kind(info)];
    if !is_dir(info) {
        details.push(size_text(info.size().max(0) as u64));
    }
    if let Some(t) = info.modification_date_time() {
        details.push(format!("Modified {}", when(&t)));
    }
    for d in details {
        let l = kit::ui::text(&d, "dim");
        l.set_ellipsize(pango::EllipsizeMode::End);
        l.set_halign(gtk::Align::Center);
        b.append(&l);
    }
    framed(&b, width, None, done)
}

/// The folders above `at`, each with the one below it: the columns before the folder shown.
/// They start where the user opened from (`root`, a place picked in the sidebar) while `at`
/// is within it, else at home, else at the drive holding `at`, else at the very top.
pub fn way_down(at: &gio::File, root: Option<&gio::File>) -> Vec<(gio::File, gio::File)> {
    let within = |top: &gio::File| at.equal(top) || at.has_prefix(top);
    let home = gio::File::for_path(glib::home_dir());
    let start = root
        .filter(|r| within(r))
        .cloned()
        .or_else(|| within(&home).then_some(home))
        .or_else(|| at.is_native().then(|| at.find_enclosing_mount(None::<&gio::Cancellable>).ok().map(|m| m.root())).flatten().filter(|r| within(r)));
    let mut out = Vec::new();
    let mut f = at.clone();
    while !start.as_ref().is_some_and(|s| f.equal(s)) {
        let Some(parent) = f.parent() else { break };
        out.push((parent.clone(), f));
        f = parent;
    }
    out.reverse();
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_closed_column_lets_go_of_its_folder() {
        if !crate::alone("columns::tests::a_closed_column_lets_go_of_its_folder") || gtk::init().is_err() {
            return;
        }
        let dir = std::env::temp_dir().join(format!("digit-column-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("a"), "x").unwrap();
        let (filter, order) = (gtk::CustomFilter::new(|_| true), gtk::MultiSorter::new());
        let col = column(&gio::File::for_path(&dir), Start { mark: None, seed: None }, (&filter, &order), Rc::new(Cell::new(22)), 200, |_| {}, |_| {});
        let store = kit::tag::get::<Rc<crate::listing::Listing>>(&col, "digit-listing").map(|l| l.model().downgrade()).expect("the column's listing");
        drop(col);
        let ctx = glib::MainContext::default();
        while ctx.iteration(false) {}
        assert!(store.upgrade().is_none(), "the folder's listing outlived its column");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn columns_start_at_the_place_opened_then_home_then_the_root() {
        let home = glib::home_dir();
        let deep = gio::File::for_path(home.join("Documents/Reports"));
        let way: Vec<_> = way_down(&deep, None).into_iter().map(|(f, _)| f.path().unwrap()).collect();
        assert_eq!(way, vec![home.clone(), home.join("Documents")]);
        assert!(way_down(&gio::File::for_path(&home), None).is_empty(), "home itself has nothing before it");
        let outside: Vec<_> = way_down(&gio::File::for_path("/usr/share"), None).into_iter().map(|(f, _)| f.path().unwrap()).collect();
        assert_eq!(outside, vec![std::path::PathBuf::from("/"), std::path::PathBuf::from("/usr")]);
        // Opened from Documents in the sidebar, the columns start there.
        let docs = gio::File::for_path(home.join("Documents"));
        let from_place: Vec<_> = way_down(&deep, Some(&docs)).into_iter().map(|(f, _)| f.path().unwrap()).collect();
        assert_eq!(from_place, vec![home.join("Documents")]);
        // Gone somewhere outside it, they start as if no place had been picked.
        assert_eq!(way_down(&gio::File::for_path("/usr/share"), Some(&docs)).len(), 2);
    }
}
