//! Settings > Modes: one card per mode that unfolds to edit it, like Window rules. Every
//! change saves at once; the shell applies it right away while the mode is on.
use crate::{desktop::saved, ui};
use gtk::{gio, glib, prelude::*};
use kit::modes::{self, ICONS, Mode, Modes};
use std::cell::{Cell, RefCell};
use std::rc::Rc;

const POWER: [(&str, &str); 4] = [("", "Default"), ("power-saver", "Power Saver"), ("balanced", "Balanced"), ("performance", "Performance")];
/// Icon tile colours for the fixed accents, in `ACCENTS` order after "wallpaper".
const HUES: [&str; 8] = ["red", "orange", "yellow", "green", "blue", "indigo", "purple", "pink"];

type Name = Rc<RefCell<String>>;
type Catalog = Rc<Vec<(String, String, Option<gio::Icon>)>>;

/// A folded card's head, kept so outside changes (Control Center, automation) show at once.
struct Head {
    name: Name,
    tile: gtk::Label,
    title: gtk::Label,
    sub: gtk::Label,
    switch: gtk::Switch,
    quiet: Rc<Cell<bool>>,
    /// Shows the mode's wallpaper in its editor, once that is made; the picker sets it elsewhere.
    wallpaper: Shown,
}

type Shown = Rc<RefCell<Option<Rc<dyn Fn(Option<&str>)>>>>;

struct State {
    list: gtk::Box,
    indicator: gtk::Switch,
    /// The modes shown, in order; a change to this list rebuilds the cards.
    names: RefCell<Vec<String>>,
    /// Names of the unfolded cards.
    open: RefCell<Vec<String>>,
    heads: RefCell<Vec<Head>>,
}

pub fn build() -> gtk::Widget {
    let (page, body) = ui::page("Modes", "Turn one on in Control Center. Settings left on Default keep your usual choice.");
    body.append(&ui::heading("Your modes"));
    let list = gtk::Box::new(gtk::Orientation::Vertical, 8);
    body.append(&list);

    body.append(&ui::heading("New mode"));
    let card = ui::card();
    let (row, end) = ui::row(Some("add"), "Add a mode", "It starts empty and changes nothing until you set it up");
    let add = ui::button("Add", "accent");
    end.append(&add);
    card.append(&row);
    body.append(&card);

    body.append(&ui::heading("Menu bar"));
    let card = ui::card();
    let (row, end) = ui::row(Some("toolbar"), "Show the active mode", "Its icon sits beside the status icons");
    let indicator = gtk::Switch::new();
    indicator.set_valign(gtk::Align::Center);
    let shown = Modes::read(&kit::prefs::read()).map_or(true, |m| m.indicator);
    ui::bind_switch(&indicator, shown, |on| saved(modes::edit(|m| {
        m.indicator = on;
        Ok(())
    })));
    end.append(&indicator);
    card.append(&row);
    body.append(&card);

    let state = Rc::new(State { list, indicator, names: RefCell::default(), open: RefCell::default(), heads: RefCell::default() });
    let weak = Rc::downgrade(&state);
    add.connect_clicked(move |_| {
        let Some(state) = weak.upgrade() else { return };
        let added = RefCell::new(String::new());
        if saved(modes::edit(|m| {
            *added.borrow_mut() = m.add();
            Ok(())
        })) {
            state.open.borrow_mut().push(added.take());
            fill(&state);
        }
    });
    fill(&state);
    kit::tag::set(&page, "modes", state);
    page.upcast()
}

/// After config.toml changed: the same modes only update their heads, so a card being
/// edited keeps its focus; added, removed or reordered modes rebuild the list.
pub fn refresh(page: &gtk::Widget) {
    let Some(state) = kit::tag::get::<Rc<State>>(page, "modes") else { return };
    let Ok(modes) = Modes::read(&kit::prefs::read()) else { return };
    let names: Vec<String> = modes.profiles.iter().map(|m| m.name.clone()).collect();
    if *state.names.borrow() != names {
        fill(&state);
        return;
    }
    for head in state.heads.borrow().iter() {
        if let Some(m) = modes.profiles.iter().find(|m| *m.name == *head.name.borrow()) {
            paint(head, &modes, m);
        }
    }
    if state.indicator.is_active() != modes.indicator {
        state.indicator.set_active(modes.indicator);
    }
}

fn fill(state: &Rc<State>) {
    ui::clear(&state.list);
    state.heads.borrow_mut().clear();
    let modes = match Modes::read(&kit::prefs::read()) {
        Ok(m) => m,
        Err(e) => {
            let card = ui::card();
            card.append(&ui::row(Some("error"), "Modes couldn't be read", &e).0);
            state.list.append(&card);
            return;
        }
    };
    *state.names.borrow_mut() = modes.profiles.iter().map(|m| m.name.clone()).collect();
    state.open.borrow_mut().retain(|n| modes.find(n).is_some());
    if modes.profiles.is_empty() {
        let card = ui::card();
        card.append(&ui::row(Some("tune"), "No modes yet", "Add one below").0);
        state.list.append(&card);
    }
    for m in &modes.profiles {
        state.list.append(&card(state, &modes, m));
    }
}

/// The tile colour: the mode's own accent, or the colour its icon gets on other pages.
fn hue(m: &Mode) -> &'static str {
    let fixed = m.accent.as_deref().and_then(|a| kit::style::ACCENTS[1..].iter().position(|(hex, _)| hex.eq_ignore_ascii_case(a)));
    fixed.map_or_else(|| ui::hue(m.glyph()), |i| HUES[i])
}

/// What a folded card says: when it's on or what turns it on, then what it changes.
fn describe(modes: &Modes, m: &Mode) -> String {
    let mut parts = Vec::new();
    if modes.current() == Some(m) {
        let until = modes.until.and_then(|t| glib::DateTime::from_unix_local(t).ok()).and_then(|t| t.format("On until %H:%M").ok());
        parts.push(until.map_or_else(|| if modes.automatic { "On automatically".into() } else { "On".into() }, String::from));
    } else if let Some(rules) = m.triggers.summary() {
        parts.push(rules);
    }
    let mut does: Vec<&str> = Vec::new();
    if m.dnd == Some(true) { does.push("Do not disturb"); }
    if m.awake == Some(true) { does.push("Keep awake"); }
    if m.night == Some(true) { does.push("Night Light"); }
    if let Some(p) = POWER.iter().find(|p| !p.0.is_empty() && Some(p.0) == m.power.as_deref()) { does.push(p.1); }
    if m.accent.is_some() { does.push("Accent"); }
    if m.wallpaper.is_some() { does.push("Wallpaper"); }
    if m.pins.is_some() { does.push("Own Dock"); }
    if !does.is_empty() {
        parts.push(does.join(", "));
    } else if parts.is_empty() {
        parts.push("Changes nothing yet".into());
    }
    parts.join(" \u{b7} ")
}

fn paint(head: &Head, modes: &Modes, m: &Mode) {
    head.tile.set_text(m.glyph());
    head.tile.set_css_classes(&["sym", "tile", hue(m)]);
    head.title.set_text(&m.name);
    head.sub.set_text(&describe(modes, m));
    let on = modes.current() == Some(m);
    if head.switch.is_active() != on {
        head.quiet.set(true);
        head.switch.set_active(on);
        head.quiet.set(false);
    }
    let show = head.wallpaper.borrow().clone();
    if let Some(show) = show { show(m.wallpaper.as_deref()); }
}

fn change(name: &Name, f: impl FnOnce(&mut Mode)) -> bool {
    saved(modes::update(&name.borrow(), f))
}

fn card(state: &Rc<State>, modes: &Modes, m: &Mode) -> gtk::Box {
    let outer = ui::card();
    let name: Name = Rc::new(RefCell::new(m.name.clone()));
    let (head, end) = ui::row(Some(m.glyph()), &m.name, "");
    let tile = head.first_child().and_downcast::<gtk::Label>().expect("row icon");
    let title = crate::desktop::name_label(head.upcast_ref()).expect("row name");
    // The row leaves out an empty subtitle; this one always has words.
    let sub = ui::text("", "sub");
    sub.set_ellipsize(gtk::pango::EllipsizeMode::End);
    sub.set_xalign(0.0);
    title.parent().and_downcast::<gtk::Box>().expect("row text").append(&sub);

    let remove = kit::app::control("delete", "danger");
    remove.add_css_class("on-hover");
    remove.set_tooltip_text(Some("Delete this mode"));
    {
        let (weak, name) = (Rc::downgrade(state), name.clone());
        remove.connect_clicked(move |b| {
            let (weak, gone) = (weak.clone(), name.borrow().clone());
            ui::ask(ui::root(b).as_ref(), &format!("Delete {gone}?"), "If it's on, your usual settings come back.", "Cancel", "Delete", "danger", move || {
                if saved(modes::edit(|m| {
                    m.remove(&gone);
                    Ok(())
                })) && let Some(state) = weak.upgrade() {
                    fill(&state);
                }
            });
        });
    }
    end.append(&remove);
    let switch = gtk::Switch::new();
    switch.set_valign(gtk::Align::Center);
    switch.set_tooltip_text(Some("Turn on until you turn it off"));
    let quiet = Rc::new(Cell::new(false));
    {
        let (name, quiet) = (name.clone(), quiet.clone());
        switch.connect_active_notify(move |sw| {
            if quiet.get() { return; }
            let (on, mode) = (sw.is_active(), name.borrow().clone());
            let done = saved(modes::edit(|m| {
                if on { m.select(Some(&mode), None) }
                else if m.current().is_some_and(|c| c.name == mode) { m.select(None, None) }
                else { Ok(()) }
            }));
            if !done {
                quiet.set(true);
                sw.set_active(!on);
                quiet.set(false);
            }
        });
    }
    end.append(&switch);
    let arrow = ui::sym("expand_more");
    end.append(&arrow);
    head.set_cursor_from_name(Some("pointer"));
    outer.append(&head);
    let wallpaper = Shown::default();
    let fold = Head { name: name.clone(), tile, title, sub, switch, quiet, wallpaper: wallpaper.clone() };
    paint(&fold, modes, m);
    state.heads.borrow_mut().push(fold);

    let reveal = gtk::Revealer::new();
    reveal.set_transition_type(gtk::RevealerTransitionType::SlideDown);
    reveal.set_transition_duration(if kit::motion::reduced() { 0 } else { 200 });
    let content = gtk::Box::new(gtk::Orientation::Vertical, 2);
    reveal.set_child(Some(&content));
    outer.append(&reveal);
    // The editor is made the first time its card opens.
    let unfold = {
        let (state, name, content, reveal, arrow, head) = (Rc::downgrade(state), name.clone(), content.downgrade(), reveal.downgrade(), arrow.downgrade(), head.downgrade());
        let wallpaper = Rc::downgrade(&wallpaper);
        move |open: bool| {
            let (Some(state), Some(content), Some(reveal), Some(arrow), Some(head)) = (state.upgrade(), content.upgrade(), reveal.upgrade(), arrow.upgrade(), head.upgrade()) else { return };
            if open && content.first_child().is_none() && let Some(wallpaper) = wallpaper.upgrade() {
                editor(&state, &content, &head, &name, &wallpaper);
            }
            reveal.set_reveal_child(open);
            arrow.set_label(if open { "expand_less" } else { "expand_more" });
            let mut list = state.open.borrow_mut();
            list.retain(|n| *n != *name.borrow());
            if open { list.push(name.borrow().clone()); }
        }
    };
    if state.open.borrow().contains(&m.name) { unfold(true); }
    let click = gtk::GestureClick::new();
    {
        let reveal = reveal.downgrade();
        click.connect_released(move |g, _, x, y| {
            // The switch and the buttons in the head act on their own; they don't fold the card.
            let hit = g.widget().and_then(|w| w.pick(x, y, gtk::PickFlags::DEFAULT));
            let control = |t: glib::Type| hit.as_ref().is_some_and(|h| h.type_().is_a(t) || h.ancestor(t).is_some());
            if control(gtk::Switch::static_type()) || control(gtk::Button::static_type()) { return; }
            if let Some(reveal) = reveal.upgrade() { unfold(!reveal.reveals_child()); }
        });
    }
    head.add_controller(click);
    outer
}

fn group(content: &gtk::Box, title: &str) {
    let l = ui::heading(title);
    l.add_css_class("inset");
    l.set_xalign(0.0);
    content.append(&l);
}

fn catalog() -> Catalog {
    let mut apps: Vec<_> = gio::AppInfo::all().into_iter().filter(|a| a.should_show())
        .filter_map(|a| Some((a.id()?.to_string(), a.display_name().to_string(), a.icon()))).collect();
    apps.sort_by_cached_key(|e| e.1.to_lowercase());
    Rc::new(apps)
}

fn editor(state: &Rc<State>, content: &gtk::Box, head: &gtk::Box, name: &Name, wallpaper: &Shown) {
    let Some(m) = Modes::read(&kit::prefs::read()).ok().and_then(|ms| ms.profiles.iter().find(|p| *p.name == *name.borrow()).cloned()) else { return };
    let apps = catalog();

    group(content, "Appearance");
    let (row, end) = ui::row(Some("label"), "Name", "");
    let entry = gtk::Entry::new();
    entry.set_text(&m.name);
    entry.set_placeholder_text(Some("Mode name"));
    entry.set_width_chars(16);
    entry.set_max_length(40);
    let mine = name.clone();
    let check = move |text: &str| {
        if text.is_empty() { return Err("Enter a name".to_string()); }
        let taken = Modes::read(&kit::prefs::read()).ok().and_then(|ms| ms.find(text).map(|o| o.name.clone()));
        if taken.is_some_and(|other| other != *mine.borrow()) { Err("Another mode has this name".into()) } else { Ok(()) }
    };
    let (weak, mine, head) = (Rc::downgrade(state), name.clone(), head.downgrade());
    ui::bind_entry(&entry, check, move |text| {
        let old = mine.borrow().clone();
        if !saved(modes::edit(|m| m.rename(&old, text))) { return false; }
        // Follow the new name before the refresh this write causes, so the card stays open.
        *mine.borrow_mut() = text.to_string();
        if let Some(state) = weak.upgrade() {
            for n in state.names.borrow_mut().iter_mut().chain(state.open.borrow_mut().iter_mut()) {
                if *n == old { *n = text.to_string(); }
            }
        }
        if let Some(l) = head.upgrade().and_then(|h| crate::desktop::name_label(h.upcast_ref())) { l.set_text(text); }
        true
    });
    end.append(&entry);
    content.append(&row);

    let (row, end) = ui::row(Some("interests"), "Icon", "");
    end.set_spacing(2);
    let buttons: Vec<_> = ICONS.iter().map(|&(glyph, title)| {
        let b = gtk::ToggleButton::new();
        b.add_css_class("ctl");
        b.add_css_class("mode-icon");
        b.set_child(Some(&ui::sym(glyph)));
        b.set_tooltip_text(Some(title));
        b.set_valign(gtk::Align::Center);
        end.append(&b);
        b
    }).collect();
    let mine = name.clone();
    ui::select_buttons(&buttons, ICONS.iter().position(|e| e.0 == m.glyph()), move |i| change(&mine, |m| m.icon = ICONS[i].0.into()));
    content.append(&row);

    let mine = name.clone();
    crate::desktop::accent_tiles(content, m.accent.as_deref().unwrap_or(""), true, move |value| {
        change(&mine, |m| m.accent = (!value.is_empty()).then(|| value.into()))
    });

    let (row, end) = ui::row(Some("wallpaper"), "Wallpaper", "");
    let file = ui::text("", "sub");
    file.set_max_width_chars(18);
    file.set_ellipsize(gtk::pango::EllipsizeMode::Middle);
    let choose = ui::button("Choose…", "");
    let reset = ui::button("Reset", "on-hover");
    end.append(&file);
    end.append(&reset);
    end.append(&choose);
    content.append(&row);
    let show = {
        let (file, reset) = (file.downgrade(), reset.downgrade());
        Rc::new(move |path: Option<&str>| {
            let (Some(file), Some(reset)) = (file.upgrade(), reset.upgrade()) else { return };
            file.set_text(path.and_then(|p| std::path::Path::new(p).file_name()?.to_str()).unwrap_or("Your usual one"));
            file.set_tooltip_text(path);
            reset.set_visible(path.is_some());
        })
    };
    show(m.wallpaper.as_deref());
    *wallpaper.borrow_mut() = Some(show.clone());
    // The shell's wallpaper picker chooses it; the page hears the new picture when it's saved.
    let mine = name.clone();
    choose.connect_clicked(move |_| {
        let mode = mine.borrow().clone();
        let argv = [std::ffi::OsStr::new("digitctl"), "mode".as_ref(), "wallpaper".as_ref(), mode.as_ref()];
        let _ = gio::Subprocess::newv(&argv, gio::SubprocessFlags::STDOUT_SILENCE | gio::SubprocessFlags::STDERR_SILENCE);
    });
    let mine = name.clone();
    reset.connect_clicked(move |_| {
        if change(&mine, |m| m.wallpaper = None) { show(None); }
    });

    group(content, "While it's on");
    tri(content, name, "do_not_disturb_on", "Do not disturb", m.dnd, |m, v| m.dnd = v);
    app_list(content, &apps, "notifications_active", "Allow notifications from", "They still show during Do not disturb", &m.allow, name, |m, v| m.allow = v);
    tri(content, name, "coffee", "Keep awake", m.awake, |m, v| m.awake = v);
    tri(content, name, "nightlight", "Night Light", m.night, |m, v| m.night = v);
    power(content, name, m.power.as_deref());
    let (row, end) = ui::row(Some("dock_to_bottom"), "Own Dock favorites", "Starts from your Dock; pins you change while it's on stay with this mode");
    let sw = gtk::Switch::new();
    sw.set_valign(gtk::Align::Center);
    let mine = name.clone();
    ui::bind_switch(&sw, m.pins.is_some(), move |on| {
        let pins = on.then(|| std::fs::read_to_string(kit::theme::state_dir().join("dock")).unwrap_or_default()
            .lines().map(str::trim).filter(|l| !l.is_empty()).map(str::to_string).collect());
        change(&mine, |m| m.pins = pins)
    });
    end.append(&sw);
    content.append(&row);

    group(content, "Turn on by itself");
    let t = &m.triggers;
    let (row, end) = ui::row(Some("schedule"), "On a schedule", "A choice you make in Control Center comes first");
    let timed = gtk::Switch::new();
    timed.set_valign(gtk::Align::Center);
    end.append(&timed);
    content.append(&row);
    let (from, to) = t.hours.unwrap_or((540, 1020));
    let clock = |m: u16| format!("{:02}:{:02}", m / 60, m % 60);
    let hours = gtk::Box::new(gtk::Orientation::Vertical, 2);
    let (row, end) = ui::row(None, "Hours", "24-hour time, and it may run past midnight");
    row.add_css_class("nested");
    let entries = [from, to].map(|at| {
        let e = gtk::Entry::new();
        e.add_css_class("mono");
        e.set_text(&clock(at));
        e.set_width_chars(5);
        e.set_max_width_chars(5);
        e.set_max_length(5);
        EntryExt::set_alignment(&e, 0.5);
        e
    });
    end.append(&entries[0]);
    end.append(&ui::text("\u{2013}", "sub"));
    end.append(&entries[1]);
    hours.append(&row);
    let (row, end) = ui::row(None, "Weekdays only", "Monday to Friday");
    row.add_css_class("nested");
    let weekdays = gtk::Switch::new();
    weekdays.set_valign(gtk::Align::Center);
    end.append(&weekdays);
    hours.append(&row);
    content.append(&hours);
    timed.bind_property("active", &hours, "sensitive").sync_create().build();
    let span = {
        let entries = entries.clone().map(|e| e.downgrade());
        move || {
            let [a, b] = entries.each_ref().map(|e| e.upgrade().and_then(|e| parse_time(&e.text())));
            a.zip(b).filter(|(a, b)| a != b)
        }
    };
    let span = Rc::new(span);
    {
        let (mine, span) = (name.clone(), span.clone());
        ui::bind_switch(&timed, t.hours.is_some(), move |on| {
            let hours = if on { Some(span().unwrap_or((540, 1020))) } else { None };
            change(&mine, |m| m.triggers.hours = hours)
        });
    }
    for e in &entries {
        let (mine, span, timed) = (name.clone(), span.clone(), timed.downgrade());
        ui::bind_entry(e, |s| parse_time(s).map(|_| ()).ok_or_else(|| "Use HH:MM, like 09:30".into()), move |_| {
            let Some(pair) = span() else {
                ui::fail("Choose two different times");
                return false;
            };
            !timed.upgrade().is_some_and(|t| t.is_active()) || change(&mine, |m| m.triggers.hours = Some(pair))
        });
    }
    let mine = name.clone();
    ui::bind_switch(&weekdays, t.weekdays, move |on| change(&mine, |m| m.triggers.weekdays = on));

    let (row, end) = ui::row(Some("wifi"), "On a Wi-Fi network", "Its name, as Wi-Fi shows it");
    let wifi = gtk::Entry::new();
    wifi.set_text(&t.wifi);
    wifi.set_placeholder_text(Some("Network name"));
    wifi.set_width_chars(16);
    wifi.set_max_length(32);
    let mine = name.clone();
    ui::bind_entry(&wifi, |_| Ok(()), move |text| change(&mine, |m| m.triggers.wifi = text.to_string()));
    end.append(&wifi);
    content.append(&row);
    app_list(content, &apps, "apps", "While an app is open", "Any of these, with a window", &t.apps, name, |m, v| m.triggers.apps = v);
}

/// Default, On or Off for one of the shell's switches.
fn tri(content: &gtk::Box, name: &Name, icon: &str, title: &str, value: Option<bool>, set: fn(&mut Mode, Option<bool>)) {
    const VALUES: [Option<bool>; 3] = [None, Some(true), Some(false)];
    let (row, end) = ui::row(Some(icon), title, "");
    let mine = name.clone();
    end.append(&ui::segmented(&["Default", "On", "Off"], VALUES.iter().position(|v| *v == value).unwrap_or(0), move |i| change(&mine, |m| set(m, VALUES[i]))));
    content.append(&row);
}

/// Power mode as on Lock & Power: Default, then a glyph for each mode, and the chosen one named
/// in the subtitle.
fn power(content: &gtk::Box, name: &Name, value: Option<&str>) {
    let said = |i: usize| if i == 0 { "Your usual mode".to_string() } else { POWER[i].1.to_string() };
    let at = POWER.iter().position(|p| Some(p.0) == value).unwrap_or(0);
    let (row, end) = ui::row(Some("bolt"), "Power mode", &said(at));
    let bar = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    bar.add_css_class("seg");
    bar.set_valign(gtk::Align::Center);
    let buttons: Vec<gtk::ToggleButton> = POWER.iter().map(|&(mode, title)| {
        let b = if mode.is_empty() { gtk::ToggleButton::with_label(title) } else {
            let b = gtk::ToggleButton::new();
            b.set_child(Some(&ui::sym(kit::power::glyph(mode))));
            b.set_tooltip_text(Some(title));
            b.update_property(&[gtk::accessible::Property::Label(title)]);
            b
        };
        b.set_focus_on_click(false);
        bar.append(&b);
        b
    }).collect();
    let (mine, sub) = (name.clone(), crate::desktop::sub_label(row.upcast_ref()));
    ui::select_buttons(&buttons, Some(at), move |i| {
        let ok = change(&mine, |m| m.power = (i > 0).then(|| POWER[i].0.to_string()));
        if ok && let Some(l) = &sub { l.set_text(&said(i)); }
        ok
    });
    end.append(&bar);
    content.append(&row);
}

/// A row that adds apps from a searchable list, with the chosen ones set in under it.
#[allow(clippy::too_many_arguments)]
fn app_list(content: &gtk::Box, apps: &Catalog, icon: &str, title: &str, sub: &str, initial: &[String], name: &Name, set: fn(&mut Mode, Vec<String>)) {
    let (row, end) = ui::row(Some(icon), title, sub);
    let mut labels = vec!["Add an app…"];
    labels.extend(apps.iter().map(|a| a.1.as_str()));
    let pick = ui::dropdown(&labels, 0);
    pick.set_expression(Some(gtk::PropertyExpression::new(gtk::StringObject::static_type(), gtk::Expression::NONE, "string")));
    pick.set_enable_search(true);
    end.append(&pick);
    content.append(&row);
    let rows = gtk::Box::new(gtk::Orientation::Vertical, 2);
    content.append(&rows);
    let chosen = Rc::new(RefCell::new(initial.to_vec()));
    let save = {
        let (chosen, name) = (chosen.clone(), name.clone());
        Rc::new(move |next: Vec<String>| {
            let ok = change(&name, |m| set(m, next.clone()));
            if ok { *chosen.borrow_mut() = next; }
            ok
        })
    };
    let add: Rc<dyn Fn(&str)> = {
        let (apps, rows, chosen, save) = (apps.clone(), rows.downgrade(), chosen.clone(), save.clone());
        Rc::new(move |id: &str| {
            let Some(rows) = rows.upgrade() else { return };
            let app = apps.iter().find(|a| a.0 == id);
            let (item, actions) = ui::row(None, app.map_or(id, |a| a.1.as_str()), if app.is_none() { "Not installed" } else { "" });
            item.add_css_class("nested");
            let image = gtk::Image::new();
            if let Some(g) = app.and_then(|a| a.2.as_ref()) { image.set_from_gicon(g); }
            image.set_pixel_size(24);
            image.set_valign(gtk::Align::Center);
            item.prepend(&image);
            let remove = kit::app::control("close", "on-hover");
            remove.set_tooltip_text(Some("Remove"));
            let (id, chosen, save, list, item_ref) = (id.to_string(), chosen.clone(), save.clone(), rows.downgrade(), item.downgrade());
            remove.connect_clicked(move |_| {
                let next: Vec<String> = chosen.borrow().iter().filter(|v| **v != id).cloned().collect();
                if save(next) && let (Some(list), Some(item)) = (list.upgrade(), item_ref.upgrade()) { list.remove(&item); }
            });
            actions.append(&remove);
            rows.append(&item);
        })
    };
    for id in initial { add(id); }
    let apps = apps.clone();
    pick.connect_selected_notify(move |p| {
        let Some(i) = p.selected().checked_sub(1) else { return };
        p.set_selected(0);
        let Some(id) = apps.get(i as usize).map(|a| a.0.clone()) else { return };
        if chosen.borrow().contains(&id) { return; }
        let mut next = chosen.borrow().clone();
        next.push(id.clone());
        if save(next) { add(&id); }
    });
}

fn parse_time(value: &str) -> Option<u16> {
    let (h, m) = value.trim().split_once(':')?;
    if h.is_empty() || h.len() > 2 || m.len() != 2 { return None; }
    let (h, m) = (h.parse::<u16>().ok()?, m.parse::<u16>().ok()?);
    (h < 24 && m < 60).then_some(h * 60 + m)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_folded_mode_says_when_it_runs_and_what_it_changes() {
        let mut modes = Modes::default();
        let blank = Mode { name: "Blank".into(), ..Default::default() };
        assert_eq!(describe(&modes, &blank), "Changes nothing yet");
        let work = modes.profiles[0].clone();
        assert_eq!(describe(&modes, &work), "Do not disturb");
        modes.profiles[0].triggers.hours = Some((540, 1020));
        modes.profiles[0].power = Some("performance".into());
        let work = modes.profiles[0].clone();
        assert_eq!(describe(&modes, &work), "Daily 09:00\u{2013}17:00 \u{b7} Do not disturb, Performance");
        modes.select(Some("Work"), None).unwrap();
        assert_eq!(describe(&modes, &work), "On \u{b7} Do not disturb, Performance");
    }

    #[test]
    fn times_need_hours_and_two_digit_minutes() {
        assert_eq!(parse_time("9:05"), Some(545));
        assert_eq!(parse_time(" 23:59 "), Some(1439));
        for bad in ["", "24:00", "12:60", "12:5", ":30", "123:00", "ab:cd"] {
            assert_eq!(parse_time(bad), None, "{bad}");
        }
    }
}
