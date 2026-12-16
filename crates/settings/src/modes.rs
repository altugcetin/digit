use crate::{desktop::saved, ui};
use gtk::{glib, prelude::*};
use kit::{
    modes::{self, ICONS, Mode, Modes},
    style::ACCENTS,
};
use std::{cell::RefCell, rc::Rc};

const HUES: [&str; 8] = ["red", "orange", "yellow", "green", "blue", "indigo", "purple", "pink"];

pub fn build() -> gtk::Widget {
    let (page, body) = ui::page("Modes", "Switch modes in Control Center. Default keeps your usual settings.");
    let content = gtk::Box::new(gtk::Orientation::Vertical, 4);
    body.append(&content);
    kit::tag::set(&page, "mode-content", content.clone());
    list(&content);
    page.upcast()
}

pub fn refresh(page: &gtk::Widget) {
    if let Some(content) = kit::tag::get::<gtk::Box>(page, "mode-content")
        && !kit::tag::has(&content, "mode-editor")
    {
        list(&content);
    }
}

fn list(body: &gtk::Box) {
    ui::clear(body);
    kit::tag::clear(body, "mode-editor");
    let modes = match Modes::read(&kit::prefs::read()) {
        Ok(m) => m,
        Err(e) => {
            body.append(&ui::text(&e, "sub"));
            return;
        }
    };
    let card = ui::card();
    body.append(&card);
    for m in &modes.profiles {
        let active = modes.current() == Some(m);
        let (row, end) = ui::row(Some(m.glyph()), &m.name, if active && modes.automatic { "Active automatically" } else if active { "Active" } else if m.triggers.enabled() { "Automatic" } else { "" });
        if let Some(tile) = row.first_child()
            && let Some(index) = ACCENTS[1..].iter().position(|(color, _)| *color == m.color) {
            tile.remove_css_class(ui::hue(m.glyph()));
            tile.add_css_class(HUES[index]);
        }
        let activate = ui::button(if active { "Turn off" } else { "Start" }, if active { "accent" } else { "" });
        let name = m.name.clone();
        let weak = body.downgrade();
        activate.connect_clicked(move |_| {
            if let Some(body) = weak.upgrade() && saved(modes::edit(|m| m.toggle(Some(&name)))) {
                list(&body);
            }
        });
        end.append(&activate);
        let edit = ui::button("Edit", "");
        let profile = m.clone();
        let weak = body.downgrade();
        let anchor = row.downgrade();
        edit.connect_clicked(move |_| {
            if let (Some(body), Some(row)) = (weak.upgrade(), anchor.upgrade()) {
                editor(&body, &row, Some(profile.clone()));
            }
        });
        end.append(&edit);
        card.append(&row);
    }
    let (row, end) = ui::row(Some("add"), "New mode", "");
    let add = ui::button("Create", "accent");
    let weak = body.downgrade();
    let anchor = row.downgrade();
    add.connect_clicked(move |_| {
        if let (Some(body), Some(row)) = (weak.upgrade(), anchor.upgrade()) {
            editor(&body, &row, None);
        }
    });
    end.append(&add);
    card.append(&row);
    body.append(&ui::heading("Menu bar"));
    let card = ui::card();
    let (row, end) = ui::row(Some("toolbar"), "Show active mode", "Show its icon beside the status icons");
    let switch = gtk::Switch::new();
    ui::bind_switch(&switch, modes.indicator, |on| saved(modes::edit(|m| {
        m.indicator = on;
        Ok(())
    })));
    end.append(&switch);
    card.append(&row);
    body.append(&card);
}

fn choice(card: &gtk::Box, title: &str, options: &[(&str, &str)], value: &str) -> gtk::DropDown {
    let (row, end) = ui::row(None, title, "");
    let labels: Vec<_> = options.iter().map(|o| o.1).collect();
    let pick = ui::dropdown(&labels, options.iter().position(|o| o.0 == value).unwrap_or(0) as u32);
    end.append(&pick);
    card.append(&row);
    pick
}

fn toggle(card: &gtk::Box, title: &str, on: Option<bool>) -> Rc<std::cell::Cell<Option<bool>>> {
    let values = [None, Some(true), Some(false)];
    let value = Rc::new(std::cell::Cell::new(on));
    let update = value.clone();
    let (row, end) = ui::row(None, title, "");
    end.append(&ui::segmented(
        &["Default", "On", "Off"],
        values.iter().position(|v| *v == on).unwrap(),
        move |i| {
            update.set(values[i]);
            true
        },
    ));
    card.append(&row);
    value
}

type Selection = Rc<RefCell<Vec<String>>>;

fn apps(card: &gtk::Box, title: &str, sub: &str, catalog: &[(String, String)], initial: &[String]) -> Selection {
    let (row, end) = ui::row(None, title, sub);
    let mut labels = vec!["Add app…"];
    labels.extend(catalog.iter().map(|(_, name)| name.as_str()));
    let pick = ui::dropdown(&labels, 0);
    pick.set_expression(Some(gtk::PropertyExpression::new(gtk::StringObject::static_type(), gtk::Expression::NONE, "string")));
    pick.set_enable_search(true);
    end.append(&pick);
    card.append(&row);
    let selected = Rc::new(RefCell::new(initial.to_vec()));
    let rows = gtk::Box::new(gtk::Orientation::Vertical, 0);
    card.append(&rows);
    let entries: Vec<_> = catalog.iter().map(|e| e.0.clone()).collect();
    let catalog = catalog.to_vec();
    let values = selected.clone();
    let add = move |id: &str| {
        let title = catalog.iter().find(|e| e.0 == id).map_or(id, |e| e.1.as_str());
        let (item, actions) = ui::row(Some("apps"), title, "");
        let remove = ui::button("Remove", "on-hover");
        let (id, values, parent, child) = (id.to_owned(), values.clone(), rows.downgrade(), item.downgrade());
        remove.connect_clicked(move |_| {
            values.borrow_mut().retain(|v| v != &id);
            if let (Some(parent), Some(child)) = (parent.upgrade(), child.upgrade()) { parent.remove(&child); }
        });
        actions.append(&remove);
        rows.append(&item);
    };
    for id in initial { add(id); }
    let values = selected.clone();
    pick.connect_selected_notify(move |p| {
        let Some(i) = p.selected().checked_sub(1) else { return };
        let Some(id) = entries.get(i as usize) else { return };
        if !values.borrow().contains(id) {
            values.borrow_mut().push(id.clone());
            add(id);
        }
        p.set_selected(0);
    });
    selected
}

fn switch(card: &gtk::Box, glyph: &str, title: &str, sub: &str, initial: bool) -> gtk::Switch {
    let (row, end) = ui::row(Some(glyph), title, sub);
    let sw = gtk::Switch::new();
    sw.set_active(initial);
    end.append(&sw);
    card.append(&row);
    sw
}

fn group(parent: &gtk::Box, title: &str) -> gtk::Box {
    parent.append(&ui::heading(title));
    let card = ui::card();
    parent.append(&card);
    card
}

fn minutes(card: &gtk::Box, title: &str, default: &str, initial: Option<u16>, options: &[u16]) -> (gtk::DropDown, impl Fn() -> Option<u16> + use<>) {
    let mut times = options.to_vec();
    if let Some(t) = initial && !times.contains(&t) { times.push(t); }
    let (row, end) = ui::row(None, title, "");
    let labels: Vec<_> = times.iter().map(|n| if *n == 0 { "Never".to_owned() } else { format!("{n} min") }).collect();
    let mut all = vec![default];
    all.extend(labels.iter().map(String::as_str));
    let pick = ui::dropdown(&all, times.iter().position(|t| Some(*t) == initial).map_or(0, |i| i as u32 + 1));
    end.append(&pick);
    card.append(&row);
    (pick.clone(), move || pick.selected().checked_sub(1).and_then(|i| times.get(i as usize).copied()))
}

fn percent(card: &gtk::Box, glyph: &str, title: &str, initial: Option<u8>, fallback: u8, min: f64) -> impl Fn() -> Option<u8> + use<> {
    let (row, end) = ui::row(Some(glyph), title, "");
    let sw = gtk::Switch::new();
    sw.set_valign(gtk::Align::Center);
    let value = gtk::Scale::with_range(gtk::Orientation::Horizontal, min, 100.0, 1.0);
    value.set_width_request(120);
    value.set_value(initial.unwrap_or(fallback) as f64);
    sw.set_active(initial.is_some());
    sw.bind_property("active", &value, "sensitive").sync_create().build();
    let label = ui::text("", "mono");
    label.set_width_chars(5);
    sw.bind_property("active", &label, "sensitive").sync_create().build();
    let number = label.clone();
    let update = move |v: &gtk::Scale| label.set_text(&format!("{:.0}%", v.value()));
    update(&value);
    value.connect_value_changed(update);
    end.append(&value);
    end.append(&number);
    end.append(&sw);
    card.append(&row);
    move || sw.is_active().then(|| value.value().round() as u8)
}

fn outputs(card: &gtk::Box, current: Option<String>) -> Rc<RefCell<Option<String>>> {
    let (row, end) = ui::row(Some("speaker"), "Sound output", "");
    end.append(&ui::text("Loading…", "sub"));
    let selected = Rc::new(RefCell::new(current.clone()));
    let weak = end.downgrade();
    let value = selected.clone();
    glib::spawn_future_local(async move {
        let mut devices: Vec<(String, String)> = gtk::gio::spawn_blocking(|| {
            let out = std::process::Command::new("digitctl").args(["mode", "outputs"]).output().ok()?;
            serde_json::from_slice(&out.stdout).ok()
        }).await.ok().flatten().unwrap_or_default();
        let Some(end) = weak.upgrade() else { return };
        ui::clear(&end);
        if devices.is_empty() && current.is_none() {
            end.append(&ui::text("No outputs available", "sub"));
            return;
        }
        if let Some(id) = &current && !devices.iter().any(|e| &e.0 == id) { devices.push((id.clone(), "Unavailable".into())); }
        let mut labels = vec!["Default"];
        labels.extend(devices.iter().map(|e| e.1.as_str()));
        let i = devices.iter().position(|e| Some(&e.0) == current.as_ref()).map_or(0, |i| i as u32 + 1);
        let pick = ui::dropdown(&labels, i);
        pick.connect_selected_notify(move |p| {
            value.replace(p.selected().checked_sub(1).and_then(|i| devices.get(i as usize)).map(|d| d.0.clone()));
        });
        end.append(&pick);
    });
    card.append(&row);
    selected
}

fn time_entry(t: u16) -> gtk::Entry {
    let entry = gtk::Entry::new();
    entry.add_css_class("search");
    entry.add_css_class("mono");
    entry.set_width_chars(5);
    entry.set_max_width_chars(5);
    entry.set_max_length(5);
    entry.set_text(&format!("{:02}:{:02}", t / 60, t % 60));
    entry
}

fn parse_time(value: &str) -> Option<u16> {
    let (h, m) = value.split_once(':')?;
    let (h, m) = (h.parse::<u16>().ok()?, m.parse::<u16>().ok()?);
    (h < 24 && m < 60).then(|| h * 60 + m)
}

fn editor(body: &gtk::Box, anchor: &gtk::Box, old: Option<Mode>) {
    if kit::tag::has(body, "mode-editor") { return; }
    kit::tag::set(body, "mode-editor", ());
    let card = anchor.parent().and_downcast::<gtk::Box>().unwrap();
    let mut item = card.first_child();
    while let Some(row) = item {
        if row != *anchor { row.set_sensitive(false); }
        item = row.next_sibling();
    }
    let reveal = gtk::Revealer::new();
    reveal.set_transition_type(gtk::RevealerTransitionType::SlideDown);
    reveal.set_transition_duration(if kit::motion::reduced() { 0 } else { 220 });
    let content = gtk::Box::new(gtk::Orientation::Vertical, 6);
    content.set_margin_start(10);
    content.set_margin_end(10);
    content.set_margin_bottom(12);
    reveal.set_child(Some(&content));
    card.insert_child_after(&reveal, Some(anchor));
    let m = old.clone().unwrap_or_default();
    let mut catalog: Vec<_> = gtk::gio::AppInfo::all().into_iter().filter(|a| a.should_show())
        .filter_map(|a| Some((a.id()?.to_string(), a.display_name().to_string()))).collect();
    catalog.sort_by_cached_key(|e| e.1.to_lowercase());

    let (row, end) = ui::row(None, "Name", "");
    let name = gtk::Entry::new();
    name.set_placeholder_text(Some("Mode name"));
    name.add_css_class("search");
    name.set_width_chars(14);
    name.set_max_length(40);
    name.set_text(&m.name);
    end.append(&name);
    let cancel = ui::button("Cancel", "");
    let save = ui::button("Save", "accent");
    let actions = anchor.last_child().and_downcast::<gtk::Box>().unwrap();
    ui::clear(&actions);
    actions.append(&cancel);
    actions.append(&save);
    content.append(&row);
    let stack = gtk::Stack::new();
    stack.set_transition_type(gtk::StackTransitionType::Crossfade);
    stack.set_transition_duration(if kit::motion::reduced() { 0 } else { 160 });
    stack.set_vhomogeneous(false);
    stack.set_interpolate_size(true);
    let tabs = ["Appearance", "Behavior", "Automation"];
    let pages = tabs.map(|title| {
        let page = gtk::Box::new(gtk::Orientation::Vertical, 2);
        stack.add_named(&page, Some(title));
        page
    });
    let target = stack.clone();
    let bar = ui::segmented(&tabs, 0, move |i| { target.set_visible_child_name(tabs[i]); true });
    bar.set_halign(gtk::Align::Center);
    content.append(&bar);
    content.append(&stack);
    let [look, behavior, rules] = pages;

    let (row, end) = ui::row(None, "Icon", "");
    let icon = Rc::new(std::cell::Cell::new(ICONS.iter().position(|e| e.0 == m.icon).unwrap_or(0)));
    let buttons: Vec<_> = ICONS.iter().map(|&(glyph, title)| {
        let b = gtk::ToggleButton::new();
        b.add_css_class("ctl");
        b.add_css_class("mode-icon");
        b.set_child(Some(&ui::sym(glyph)));
        b.set_tooltip_text(Some(title));
        end.append(&b);
        b
    }).collect();
    end.set_spacing(3);
    let update = icon.clone();
    let tile = anchor.first_child().and_downcast::<gtk::Label>().unwrap();
    let preview = tile.clone();
    ui::select_buttons(&buttons, Some(icon.get()), move |i| {
        update.set(i);
        preview.set_text(ICONS[i].0);
        true
    });
    look.append(&row);
    let (row, end) = ui::row(None, "Icon color", "");
    let color = Rc::new(std::cell::Cell::new(ACCENTS[1..].iter().position(|e| e.0 == m.color).unwrap_or(0)));
    let mut swatches = Vec::new();
    for &(hex, label) in &ACCENTS[1..] {
        let b = gtk::ToggleButton::new();
        b.add_css_class("swatch");
        b.set_tooltip_text(Some(label));
        let dot = gtk::DrawingArea::new();
        dot.set_size_request(22, 22);
        let (r, g, blue) = kit::pictures::rgb(hex);
        dot.set_draw_func(move |_, cr, w, h| {
            cr.arc(w as f64 / 2.0, h as f64 / 2.0, w.min(h) as f64 / 2.0, 0.0, std::f64::consts::TAU);
            cr.set_source_rgb(r, g, blue);
            let _ = cr.fill();
        });
        b.set_child(Some(&dot));
        end.append(&b);
        swatches.push(b);
    }
    let update = color.clone();
    let paint = move |i: usize| {
        tile.set_css_classes(&["sym", "tile", HUES[i]]);
        update.set(i);
        true
    };
    paint(color.get());
    ui::select_buttons(&swatches, Some(color.get()), paint);
    look.append(&row);
    let accent = Rc::new(RefCell::new(m.accent.clone()));
    let update = accent.clone();
    crate::desktop::accent_tiles(&look, m.accent.as_deref().unwrap_or(""), true, move |value| {
        update.replace((!value.is_empty()).then(|| value.to_string()));
        true
    });
    let card = look;
    let image = Rc::new(RefCell::new(m.wallpaper));
    let (row, end) = ui::row(None, "Wallpaper", "");
    let file = ui::text("", "sub");
    file.set_max_width_chars(16);
    file.set_ellipsize(gtk::pango::EllipsizeMode::Middle);
    end.append(&file);
    let selected = image.clone();
    let update = Rc::new(move |path: Option<String>| {
        file.set_text(
            path.as_deref()
                .and_then(|p| std::path::Path::new(p).file_name()?.to_str())
                .unwrap_or("Default"),
        );
        file.set_tooltip_text(path.as_deref());
        selected.replace(path);
    });
    let initial = image.borrow().clone();
    update(initial);
    let choose = ui::button("Choose…", "");
    let clear = ui::button("Reset", "on-hover");
    end.append(&choose);
    end.append(&clear);
    card.append(&row);
    let set = update.clone();
    choose.connect_clicked(move |b| {
        let set = set.clone();
        ui::choose_image(ui::root(b), &glib::home_dir(), move |path| {
            set(Some(path.to_string_lossy().into_owned()))
        });
    });
    clear.connect_clicked(move |_| update(None));
    let card = group(&behavior, "Focus");
    let dnd = toggle(&card, "Do not disturb", m.dnd);
    let allow = apps(&card, "Allow notifications", "Even during Do Not Disturb", &catalog, &m.allow);
    let privacy = switch(&card, "visibility_off", "Privacy", "Hide notifications, clipboard history and desktop icons", m.privacy);
    let (timer, focus) = minutes(&card, "Focus timer", "Off", m.focus, &[15, 25, 45, 50, 60, 90]);
    let (pause, rest) = minutes(&card, "Break after focus", "No break", (m.rest > 0).then_some(m.rest), &[5, 10, 15, 20]);
    pause.set_sensitive(timer.selected() > 0);
    timer.connect_selected_notify(move |pick| pause.set_sensitive(pick.selected() > 0));
    let card = group(&behavior, "Display and power");
    let awake = toggle(&card, "Keep awake", m.awake);
    let night = toggle(&card, "Night Light", m.night);
    let (_, off) = minutes(&card, "Turn display off", "Default", m.display_off, &[0, 1, 2, 5, 10, 15, 30, 60]);
    let brightness = percent(&card, "light_mode", "Brightness", m.brightness, 60, 1.0);
    let profiles = [("", "Default"), ("power-saver", "Power Saver"), ("balanced", "Balanced"), ("performance", "Performance")];
    let power = choice(&card, "Power mode", &profiles, m.power.as_deref().unwrap_or(""));
    let card = group(&behavior, "Sound");
    let volume = percent(&card, "volume_up", "Volume", m.volume, 40, 0.0);
    let mute = switch(&card, "mic_off", "Mute microphone", "", m.mute_mic);
    let output = outputs(&card, m.output.clone());
    let card = group(&behavior, "Workspace and apps");
    let workspace_names: Vec<_> = (1..=20).map(|n| n.to_string()).collect();
    let mut labels = vec!["Stay here"];
    labels.extend(workspace_names.iter().map(String::as_str));
    let (row, end) = ui::row(Some("view_column"), "Switch workspace", "When the mode starts");
    let workspace = ui::dropdown(&labels, u32::from(m.workspace.unwrap_or(0).min(20)));
    end.append(&workspace);
    card.append(&row);
    let launch = apps(&card, "Open apps", "Skip apps already running", &catalog, &m.launch);
    let custom = switch(&card, "dock_to_bottom", "Custom Dock", "Keep separate favorites for this mode", m.pins.is_some());
    let favorites = gtk::Box::new(gtk::Orientation::Vertical, 0);
    let pins = apps(&favorites, "Favorites", "Shown in the order you add them", &catalog, m.pins.as_deref().unwrap_or_default());
    custom.bind_property("active", &favorites, "visible").sync_create().build();
    card.append(&favorites);

    let t = &m.triggers;
    let hint = ui::text("Any matching rule starts this mode. Manual choices take priority, then the first match in the list.", "sub");
    hint.set_wrap(true);
    hint.set_margin_top(10);
    rules.append(&hint);
    let card = group(&rules, "Schedule");
    let schedule = switch(&card, "schedule", "Time range", "Use local time, including overnight", t.hours.is_some());
    let (row, end) = ui::row(None, "From and to", "24-hour time");
    let (start, finish) = t.hours.unwrap_or((540, 1020));
    let from = time_entry(start);
    let to = time_entry(finish);
    end.append(&from);
    end.append(&ui::text("–", "sub"));
    end.append(&to);
    card.append(&row);
    schedule.bind_property("active", &row, "sensitive").sync_create().build();
    let weekdays = switch(&card, "calendar_today", "Weekdays only", "Monday through Friday", t.weekdays);
    schedule.bind_property("active", &weekdays, "sensitive").sync_create().build();
    let card = group(&rules, "Activity");
    let triggers = apps(&card, "Apps running", "While any of these apps has a window", &catalog, &t.apps);
    let fullscreen = switch(&card, "fullscreen", "Full screen", "On any display", t.fullscreen);
    let recording = switch(&card, "videocam", "Recording", "Recording or streaming with Digit", t.recording);
    let sharing = switch(&card, "screen_share", "Screen sharing", "While a screen capture is detected", t.sharing);
    let card = group(&rules, "Connections and battery");
    let (row, end) = ui::row(Some("wifi"), "Wi-Fi network", "Leave blank to ignore Wi-Fi");
    let wifi = gtk::Entry::new();
    wifi.add_css_class("search");
    wifi.set_placeholder_text(Some("Network name"));
    wifi.set_text(&t.wifi);
    end.append(&wifi);
    card.append(&row);
    let external = switch(&card, "monitor", "Multiple displays", "Two or more connected", t.external);
    let battery = percent(&card, "battery_low", "Battery at or below", t.battery, 20, 1.0);
    let actions = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    actions.set_margin_top(8);
    actions.set_halign(gtk::Align::End);
    content.append(&actions);
    let weak = body.downgrade();
    cancel.connect_clicked(move |_| {
        if let Some(body) = weak.upgrade() { list(&body); }
    });
    if let Some(profile) = old.clone() {
        let remove = ui::button("Delete", "danger");
        let weak = body.downgrade();
        remove.connect_clicked(move |b| {
            let weak = weak.clone();
            let profile = profile.clone();
            ui::ask(ui::root(b).as_ref(), "Delete mode?", "This also turns the mode off if it is active.", "Cancel", "Delete", "danger", move || {
                if let Some(body) = weak.upgrade() && saved(modes::edit(|m| m.replace(Some(&profile), None))) {
                    list(&body);
                }
            });
        });
        actions.append(&remove);
    }
    let weak = body.downgrade();
    reveal.set_reveal_child(true);
    name.grab_focus();
    save.connect_clicked(move |_| {
        let Some(body) = weak.upgrade() else { return };
        let hours = if schedule.is_active() {
            let Some(pair) = parse_time(&from.text()).zip(parse_time(&to.text())).filter(|(a, b)| a != b) else {
                ui::fail("Choose two different times in HH:MM format");
                return;
            };
            Some(pair)
        } else { None };
        let power = profiles[power.selected() as usize].0;
        let profile = Mode {
            name: name.text().trim().into(),
            icon: ICONS[icon.get()].0.into(),
            color: ACCENTS[color.get() + 1].0.into(),
            accent: accent.borrow().clone(),
            wallpaper: image.borrow().clone(),
            dnd: dnd.get(), awake: awake.get(), night: night.get(),
            power: (!power.is_empty()).then(|| power.into()),
            brightness: brightness(), display_off: off(), volume: volume(), mute_mic: mute.is_active(),
            output: output.borrow().clone(), privacy: privacy.is_active(), allow: allow.borrow().clone(),
            pins: custom.is_active().then(|| pins.borrow().clone()), launch: launch.borrow().clone(),
            workspace: (workspace.selected() > 0).then(|| workspace.selected() as u8),
            focus: focus(), rest: rest().unwrap_or_default(),
            triggers: modes::Triggers {
                hours, weekdays: weekdays.is_active(), apps: triggers.borrow().clone(), wifi: wifi.text().into(),
                external: external.is_active(), fullscreen: fullscreen.is_active(), battery: battery(),
                recording: recording.is_active(), sharing: sharing.is_active(),
            },
        };
        if saved(modes::edit(|m| m.replace(old.as_ref(), Some(profile)))) { list(&body); }
    });
}
