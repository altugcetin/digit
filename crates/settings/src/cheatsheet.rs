//! The shortcut cheat sheet: every shortcut in effect, grouped as Settings > Keyboard lists them,
//! to look one up rather than change it. Opens over everything, or as a window when set to.

use crate::{prefs, ui};
use gtk::{glib, pango, prelude::*};
use gtk4_layer_shell::LayerShell;
use kit::keybinds::{self, Act, Bind, Win};
use std::cell::{Cell, RefCell};
use std::rc::Rc;

/// The preference that opens the sheet as an ordinary window.
pub const AS_WINDOW: &str = "shortcuts_window";

/// The narrowest a column of groups gets before there's one column fewer.
const COLUMN: f64 = 400.0;

thread_local! {
    static OPEN: RefCell<Option<glib::WeakRef<gtk::ApplicationWindow>>> = const { RefCell::new(None) };
}

/// A shortcut as the sheet lists it: what it does, its key combinations ("SUPER + K"), and what
/// it does that its name can't say.
#[derive(Debug, PartialEq)]
struct Entry {
    label: String,
    combos: Vec<String>,
    note: String,
}

struct Group {
    name: &'static str,
    entries: Vec<Entry>,
}

/// Opens the sheet, or closes it when it's open: its shortcut shows and hides it. A window
/// behind others comes to the front instead.
pub fn toggle(app: &gtk::Application) {
    if let Some(w) = OPEN.with(|o| o.borrow().as_ref().and_then(glib::WeakRef::upgrade)) {
        if w.is_layer_window() || w.is_active() {
            w.close();
        } else {
            w.present();
        }
        return;
    }
    open(app);
}

/// Going to or moving the window to one numbered workspace, listed as one row for all.
fn numbered(b: &Bind) -> bool {
    matches!(b.act, Act::Window(Win::Workspace(_) | Win::ToWorkspace(_)))
}

/// The workspaces' keys as one row: the modifiers and the first to the last workspace's key.
fn spaces_entry(label: &str, modifier: &str, keys: &[String]) -> Option<Entry> {
    let set: Vec<&String> = keys.iter().filter(|k| !k.is_empty()).collect();
    let (first, last) = (set.first()?, set.last()?);
    if modifier.is_empty() {
        return None;
    }
    let span = if first == last { (*first).clone() } else { format!("{first}…{last}") };
    Some(Entry { label: label.into(), combos: vec![format!("{modifier} + {span}")], note: String::new() })
}

/// Every shortcut in effect that the compositor can do, by group, in the Keyboard page's order;
/// media keys, which need no learning, after the rest, and the user's own last. Keys the
/// compositor can't bind (`usable` says) are left out, and a shortcut with none left too.
fn groups(all: &[Bind], spaces: &keybinds::Spaces, custom: &[(String, String, String)], across: bool, usable: &dyn Fn(&str) -> bool) -> Vec<Group> {
    let keys = |k: &str| keybinds::combos(k).into_iter().filter(|c| usable(c)).collect::<Vec<_>>();
    let mut out: Vec<Group> = Vec::new();
    for b in all.iter().filter(|b| !numbered(b)) {
        let combos = keys(&b.keys);
        if combos.is_empty() {
            continue;
        }
        let entry = Entry { label: b.label.clone(), combos, note: keybinds::note(b, across).unwrap_or_default() };
        match out.iter_mut().find(|g| g.name == b.group) {
            Some(g) => g.entries.push(entry),
            None => out.push(Group { name: b.group, entries: vec![entry] }),
        }
    }
    let rows = [spaces_entry("Go to a workspace", &spaces.go, &spaces.keys), spaces_entry("Move the window to a workspace", &spaces.to, &spaces.keys)];
    let rows: Vec<Entry> = rows.into_iter().flatten().collect();
    if !rows.is_empty() && all.iter().any(numbered) {
        if let Some(g) = out.iter_mut().find(|g| g.name == "Workspaces") {
            g.entries.splice(0..0, rows);
        } else {
            out.push(Group { name: "Workspaces", entries: rows });
        }
    }
    if let Some(at) = out.iter().position(|g| g.name == "Media keys") {
        let media = out.remove(at);
        out.push(media);
    }
    let own: Vec<Entry> = custom
        .iter()
        .filter(|(k, command, _)| !keys(k).is_empty() && !command.trim().is_empty())
        .map(|(k, command, label)| Entry { label: if label.is_empty() { command.clone() } else { label.clone() }, combos: keys(k), note: String::new() })
        .collect();
    if !own.is_empty() {
        out.push(Group { name: "Your shortcuts", entries: own });
    }
    out
}

/// What a search finds a shortcut by: its name and its keys as they're shown.
fn haystack(e: &Entry) -> String {
    let keys: Vec<String> = e.combos.iter().map(|c| keybinds::label(c)).collect();
    format!("{} {} {}", e.label, keys.join(" "), e.note).to_lowercase()
}

/// Whether every word of `query` is in `hay`.
fn found(hay: &str, query: &str) -> bool {
    query.split_whitespace().all(|w| hay.contains(&w.to_lowercase()))
}

/// How many columns of groups fit `width`.
fn columns_for(width: f64) -> usize {
    ((width / COLUMN).floor() as usize).clamp(1, 3)
}

/// Puts groups of these sizes into `columns` columns, in order, each into the shortest column so
/// far, so the columns end about level. Returns each group's column.
fn spread(sizes: &[usize], columns: usize) -> Vec<usize> {
    let mut filled = vec![0usize; columns.max(1)];
    sizes
        .iter()
        .map(|size| {
            let at = (0..filled.len()).min_by_key(|&c| (filled[c], c)).unwrap_or(0);
            filled[at] += size;
            at
        })
        .collect()
}

fn row(e: &Entry) -> gtk::Box {
    let row = gtk::Box::new(gtk::Orientation::Horizontal, 12);
    row.add_css_class("row");
    row.add_css_class("cheat-row");
    let name = ui::text(&e.label, "cheat-name");
    name.set_hexpand(true);
    name.set_ellipsize(pango::EllipsizeMode::End);
    row.append(&name);
    if !e.note.is_empty() {
        row.set_tooltip_text(Some(&e.note));
    }
    let keys = gtk::Box::new(gtk::Orientation::Horizontal, 4);
    keys.set_valign(gtk::Align::Center);
    for (i, combo) in e.combos.iter().enumerate() {
        if i > 0 {
            keys.append(&ui::text("or", "cheat-or"));
        }
        for part in combo.split('+').map(str::trim).filter(|p| !p.is_empty()) {
            keys.append(&ui::text(&keybinds::label(part), "cheat-key"));
        }
    }
    row.append(&keys);
    row
}

/// A group's heading and card, and its rows with what a search finds each by.
struct Shown {
    widget: gtk::Box,
    rows: Vec<(gtk::Box, String)>,
}

fn open(app: &gtk::Application) {
    use gtk4_layer_shell::{Edge, KeyboardMode, Layer};
    let overlay = !prefs::get_bool(&prefs::read(), AS_WINDOW, false);
    let window = gtk::ApplicationWindow::builder().application(app).title("Keyboard shortcuts").default_width(980).default_height(680).build();
    window.set_decorated(false);
    kit::scroll::smooth(&window);
    if overlay {
        window.add_css_class("digit-dialog");
        window.init_layer_shell();
        window.set_namespace(Some("digit-settings"));
        window.set_layer(Layer::Overlay);
        window.set_keyboard_mode(KeyboardMode::Exclusive);
        for edge in [Edge::Top, Edge::Bottom, Edge::Left, Edge::Right] {
            window.set_anchor(edge, true);
        }
        window.set_exclusive_zone(-1);
    } else {
        window.add_css_class("digit-settings");
    }
    let root = gtk::Box::new(gtk::Orientation::Vertical, 0);
    root.add_css_class("cheat");
    let head = gtk::Box::new(gtk::Orientation::Horizontal, 10);
    head.add_css_class("cheat-head");
    let title = ui::text("Keyboard shortcuts", "cheat-title");
    title.set_hexpand(true);
    head.append(&title);
    let find = gtk::SearchEntry::new();
    find.add_css_class("search");
    find.set_placeholder_text(Some("Search shortcuts"));
    find.set_valign(gtk::Align::Center);
    head.append(&find);
    let change = ui::button("Change shortcuts", "");
    head.append(&change);
    if overlay {
        let close = kit::app::control("close", "close");
        close.set_tooltip_text(Some("Close"));
        let w = window.downgrade();
        close.connect_clicked(move |_| if let Some(w) = w.upgrade() { w.close(); });
        head.append(&close);
        root.append(&head);
    } else {
        head.append(&kit::app::controls(&window, crate::APP_ID));
        let handle = gtk::WindowHandle::new();
        handle.set_child(Some(&head));
        root.append(&handle);
    }

    let all: Vec<Bind> = keybinds::all().into_iter().filter(kit::setup::supports).collect();
    let list = if kit::setup::kind().is_some() { groups(&all, &keybinds::spaces(), &keybinds::custom(), keybinds::spaces_across(), &kit::setup::can_bind) } else { Vec::new() };
    let shown: Rc<Vec<Shown>> = Rc::new(
        list.iter()
            .map(|g| {
                let widget = gtk::Box::new(gtk::Orientation::Vertical, 0);
                widget.append(&ui::heading(g.name));
                let card = ui::card();
                let rows = g.entries.iter().map(|e| {
                    let r = row(e);
                    card.append(&r);
                    (r, haystack(e))
                }).collect();
                widget.append(&card);
                Shown { widget, rows }
            })
            .collect(),
    );
    let columns = gtk::Box::new(gtk::Orientation::Horizontal, 18);
    columns.set_homogeneous(true);
    columns.add_css_class("cheat-body");
    let empty = ui::text(if kit::setup::kind().is_some() { "No shortcut matches" } else { "digit sets shortcuts on Hyprland and niri" }, "cheat-empty");
    empty.set_halign(gtk::Align::Center);
    empty.set_visible(shown.is_empty());
    let body = gtk::Box::new(gtk::Orientation::Vertical, 0);
    body.append(&columns);
    body.append(&empty);
    let scroll = gtk::ScrolledWindow::new();
    scroll.set_hscrollbar_policy(gtk::PolicyType::Never);
    scroll.set_vexpand(true);
    scroll.set_child(Some(&body));
    root.append(&scroll);

    // Lays the groups out again in `n` columns, after a search or a resize.
    let count = Rc::new(Cell::new(0usize));
    let layout: Rc<dyn Fn(usize)> = {
        let (shown, columns, count) = (shown.clone(), columns.downgrade(), count.clone());
        Rc::new(move |n| {
            let Some(columns) = columns.upgrade() else { return };
            count.set(n);
            for s in shown.iter() {
                if let Some(parent) = s.widget.parent().and_downcast::<gtk::Box>() {
                    parent.remove(&s.widget);
                }
            }
            while let Some(c) = columns.first_child() {
                columns.remove(&c);
            }
            let stacks: Vec<gtk::Box> = (0..n).map(|_| gtk::Box::new(gtk::Orientation::Vertical, 0)).collect();
            for s in &stacks {
                s.set_valign(gtk::Align::Start);
                columns.append(s);
            }
            let visible: Vec<&Shown> = shown.iter().filter(|s| s.widget.is_visible()).collect();
            // A heading counts about as much as two rows.
            let sizes: Vec<usize> = visible.iter().map(|s| s.rows.iter().filter(|(r, _)| r.is_visible()).count() + 2).collect();
            for (s, at) in visible.iter().zip(spread(&sizes, n)) {
                stacks[at].append(&s.widget);
            }
            for s in shown.iter().filter(|s| !s.widget.is_visible()) {
                stacks[0].append(&s.widget);
            }
        })
    };
    {
        let (shown, layout, count, empty) = (shown.clone(), layout.clone(), count.clone(), empty.downgrade());
        find.connect_search_changed(move |f| {
            let query = f.text().to_string();
            let mut any = false;
            for s in shown.iter() {
                let mut some = false;
                for (r, hay) in &s.rows {
                    let hit = found(hay, &query);
                    r.set_visible(hit);
                    some |= hit;
                }
                s.widget.set_visible(some);
                any |= some;
            }
            if let Some(empty) = empty.upgrade() {
                empty.set_visible(!any);
            }
            layout(count.get());
        });
    }
    // Fewer columns as it narrows: the scroller's width arrives with each new size. The layout
    // waits for an idle moment, as moving widgets while sizes are handed out is refused.
    {
        let (layout, count) = (layout.clone(), count.clone());
        scroll.hadjustment().connect_page_size_notify(move |adj| {
            let n = columns_for(adj.page_size());
            if n == count.get() || adj.page_size() <= 0.0 {
                return;
            }
            count.set(n);
            let layout = layout.clone();
            glib::idle_add_local_once(move || layout(n));
        });
    }

    let closing = Rc::new(Cell::new(false));
    if overlay {
        let mon = gtk::gdk::Display::default().and_then(|d| d.monitors().item(0)).and_downcast::<gtk::gdk::Monitor>().map(|m| m.geometry());
        let (mw, mh) = mon.map(|g| (g.width(), g.height())).unwrap_or((1600, 900));
        let (w, h) = kit::ui::remembered("shortcuts_size").unwrap_or((980.min(mw * 92 / 100), 680.min(mh * 88 / 100)));
        let (w, h) = (w.clamp(480, (mw - 32).max(480)), h.clamp(360, (mh - 32).max(360)));
        root.set_size_request(w, h);
        layout(columns_for(f64::from(w)));
        let (layer, backdrop) = ui::overlay_card(&root);
        window.set_child(Some(&layer));
        ui::overlay_handling(window.upcast_ref(), &backdrop, &root, Some("shortcuts_size"));
        backdrop.set_opacity(0.0);
        ui::settle(&backdrop, &root, 0, true, || {});
        let (closing, root) = (closing.clone(), root.clone());
        window.connect_close_request(move |w| {
            if closing.replace(true) {
                return glib::Propagation::Proceed;
            }
            let w = w.clone();
            ui::settle(&backdrop, &root, 0, false, move || w.close());
            glib::Propagation::Stop
        });
    } else {
        layout(columns_for(980.0));
        let layer = gtk::Overlay::new();
        layer.set_widget_name(ui::SHEET_LAYER);
        layer.set_child(Some(&root));
        window.set_child(Some(&layer));
    }
    {
        let (app, w) = (app.clone(), window.downgrade());
        change.connect_clicked(move |_| {
            if let Some(w) = w.upgrade() {
                w.close();
            }
            crate::present(&app, Some("keyboard"));
        });
    }
    // Escape empties the search first, then closes the sheet.
    let leave = {
        let (w, find) = (window.downgrade(), find.downgrade());
        move || {
            let Some(find) = find.upgrade() else { return };
            if !find.text().is_empty() {
                find.set_text("");
            } else if let Some(w) = w.upgrade() {
                w.close();
            }
        }
    };
    // Caught before the search field, which would take Escape for itself as well.
    let keys = gtk::EventControllerKey::new();
    keys.set_propagation_phase(gtk::PropagationPhase::Capture);
    {
        let w = window.downgrade();
        keys.connect_key_pressed(move |_, key, _, mods| {
            let ctrl = mods.contains(gtk::gdk::ModifierType::CONTROL_MASK);
            if key == gtk::gdk::Key::Escape {
                leave();
            } else if ctrl && matches!(key, gtk::gdk::Key::w | gtk::gdk::Key::q) {
                if let Some(w) = w.upgrade() {
                    w.close();
                }
            } else {
                return glib::Propagation::Proceed;
            }
            glib::Propagation::Stop
        });
    }
    window.add_controller(keys);
    // Typing anywhere searches.
    find.set_key_capture_widget(Some(&window));
    OPEN.with(|o| *o.borrow_mut() = Some(window.downgrade()));
    window.connect_destroy(|w| {
        OPEN.with(|o| {
            if o.borrow().as_ref().and_then(glib::WeakRef::upgrade).is_none_or(|open| open == *w) {
                o.take();
            }
        });
    });
    window.present();
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bind(id: &str, group: &'static str, keys: &str, act: Act) -> Bind {
        Bind { id: id.into(), group, label: id.into(), keys: keys.into(), act, opts: Default::default(), window: false }
    }

    #[test]
    fn the_sheet_lists_what_is_on_keys_with_workspaces_in_one_row_and_media_keys_last() {
        let all = vec![
            bind("mute", "Media keys", "XF86AudioMute", Act::Ctl("key mute".into())),
            bind("launcher", "Shell", "ALT + SPACE", Act::Ctl("key launcher".into())),
            bind("dock", "Shell", "", Act::Ctl("key dock".into())),
            bind("workspace-1", "Workspaces", "SUPER + 1", Act::Window(Win::Workspace(1))),
            bind("workspace-next", "Workspaces", "SUPER + PAGE_DOWN, SUPER + mouse_down", Act::Window(Win::StepWorkspace(1))),
        ];
        let custom = vec![("SUPER + B".into(), "firefox".into(), String::new()), ("SUPER + N".into(), String::new(), "Nothing".into())];
        let g = groups(&all, &keybinds::Spaces::default(), &custom, false, &|_| true);
        let names: Vec<&str> = g.iter().map(|g| g.name).collect();
        assert_eq!(names, ["Shell", "Workspaces", "Media keys", "Your shortcuts"]);
        assert_eq!(g[0].entries.len(), 1, "a turned-off shortcut isn't listed");
        assert_eq!(g[1].entries[0], Entry { label: "Go to a workspace".into(), combos: vec!["SUPER + 1…0".into()], note: String::new() });
        assert_eq!(g[1].entries[1].label, "Move the window to a workspace");
        assert_eq!(g[1].entries[2].combos, ["SUPER + PAGE_DOWN", "SUPER + mouse_down"]);
        assert_eq!(g[3].entries.len(), 1, "an own shortcut with nothing to run binds nothing");
        assert_eq!(g[3].entries[0].label, "firefox");
    }

    #[test]
    fn workspace_keys_turned_off_leave_their_row_out() {
        let spaces = keybinds::Spaces { to: String::new(), ..Default::default() };
        let all = vec![bind("workspace-1", "Workspaces", "SUPER + 1", Act::Window(Win::Workspace(1)))];
        let g = groups(&all, &spaces, &[], false, &|_| true);
        assert_eq!(g[0].entries.len(), 1);
        assert_eq!(spaces_entry("x", "SUPER", &["".into(), "2".into(), "".into()]).unwrap().combos, ["SUPER + 2"]);
    }

    #[test]
    fn keys_the_compositor_cant_bind_are_left_out_and_shortcuts_with_none_left() {
        let all = vec![
            bind("launcher", "Shell", "SUPER", Act::Ctl("key launcher".into())),
            bind("appgrid", "Shell", "SUPER, SUPER + A", Act::Ctl("key appgrid".into())),
        ];
        let custom = vec![("SUPER".into(), "firefox".into(), String::new())];
        let niri = |k: &str| !keybinds::super_alone(k);
        let g = groups(&all, &keybinds::Spaces::default(), &custom, false, &niri);
        assert_eq!(g.len(), 1, "nothing of the user's own is left");
        assert_eq!(g[0].entries.len(), 1);
        assert_eq!(g[0].entries[0].combos, ["SUPER + A"]);
    }

    #[test]
    fn search_takes_every_word_from_names_and_shown_keys() {
        let e = Entry { label: "Spotlight".into(), combos: vec!["ALT + SPACE".into()], note: String::new() };
        let hay = haystack(&e);
        assert!(found(&hay, "spot"));
        assert!(found(&hay, "Alt space"));
        assert!(!found(&hay, "spot ctrl"));
        assert!(found(&hay, ""));
    }

    #[test]
    fn groups_spread_over_the_columns_that_fit_ending_about_level() {
        assert_eq!(columns_for(300.0), 1);
        assert_eq!(columns_for(850.0), 2);
        assert_eq!(columns_for(2000.0), 3);
        assert_eq!(spread(&[20, 4, 6, 8], 2), [0, 1, 1, 1]);
        assert_eq!(spread(&[5, 5, 5], 3), [0, 1, 2]);
        assert_eq!(spread(&[3, 3], 1), [0, 0]);
    }
}
