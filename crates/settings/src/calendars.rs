//! Settings > Calendars: the ones the notch and the calendar show events from.

use crate::ui;
use gtk::{gio, glib, prelude::*};
use kit::calendars::{self, Calendar, Trouble};
use std::cell::RefCell;
use std::rc::Rc;

pub fn build() -> gtk::Widget {
    let (scroll, body) = ui::page("Calendars", "Their events show in the notch and in the calendar.");
    let card = ui::card();
    fill(&card);
    body.append(&card);
    scroll.upcast()
}

fn fill(card: &gtk::Box) {
    while let Some(child) = card.first_child() { card.remove(&child); }
    for calendar in calendars::read() {
        let sub = match (calendar.online(), calendar.user.is_empty()) {
            (false, _) => calendar.address.clone(),
            // Without a name of its own, the server is its title.
            (true, _) if calendar.name.is_empty() => calendar.user.clone(),
            (true, true) => calendar.place().to_string(),
            (true, false) => format!("{} \u{b7} {}", calendar.place(), calendar.user),
        };
        let (row, end) = ui::row(Some(if calendar.online() { "calendar_month" } else { "draft" }), calendar.title(), &sub);
        if calendar.online() {
            let edit = kit::app::control("edit", "on-hover");
            edit.set_tooltip_text(Some("Edit"));
            let (weak, was) = (card.downgrade(), calendar.clone());
            edit.connect_clicked(move |b| if let Some(card) = weak.upgrade() { ask(&card, ui::root(b), Some(was.clone())); });
            end.append(&edit);
        }
        let remove = kit::app::control("close", "on-hover");
        remove.set_tooltip_text(Some("Remove"));
        let weak = card.downgrade();
        remove.connect_clicked(move |_| {
            let Some(card) = weak.upgrade() else { return };
            let mut all = calendars::read();
            all.retain(|c| !c.is(&calendar));
            save(&card, &all);
        });
        end.append(&remove);
        card.append(&row);
    }
    let (row, end) = ui::row(Some("add"), "Add a calendar", "By its address, or from an .ics file");
    let file = ui::button("File\u{2026}", "");
    let weak = card.downgrade();
    file.connect_clicked(move |b| {
        let weak = weak.clone();
        ui::choose_picture(ui::root(b), &glib::home_dir(), "Choose a calendar", ("Calendars", &["text/calendar"]), move |path| {
            let Some(card) = weak.upgrade() else { return };
            let short = path.strip_prefix(glib::home_dir()).ok().map(|p| std::path::Path::new("~").join(p));
            let Some(path) = short.as_deref().unwrap_or(&path).to_str() else { ui::fail("That file's name can't be used"); return };
            let calendar = Calendar::new(path);
            glib::spawn_future_local(async move {
                match check(calendar).await {
                    Ok(calendar) => { if let Err(e) = put(&card, None, calendar) { ui::fail(&e); } }
                    Err((_, e)) => ui::fail(e.said()),
                }
            });
        });
    });
    let address = ui::button("Address\u{2026}", "accent");
    let weak = card.downgrade();
    address.connect_clicked(move |b| if let Some(card) = weak.upgrade() { ask(&card, ui::root(b), None); });
    end.append(&file);
    end.append(&address);
    card.append(&row);
}

/// Saves the list and shows it once the click that changed it is over (its button is among the
/// ones redrawn).
fn save(card: &gtk::Box, all: &[Calendar]) -> bool {
    if let Err(e) = calendars::save(all) {
        ui::fail(&e);
        return false;
    }
    let weak = card.downgrade();
    glib::idle_add_local_once(move || if let Some(card) = weak.upgrade() { fill(&card); });
    true
}

/// Puts `calendar` in the list, in the place of `was` if it was there already.
fn put(card: &gtk::Box, was: Option<&Calendar>, calendar: Calendar) -> Result<(), String> {
    let mut all = calendars::read();
    place(&mut all, was, calendar)?;
    if save(card, &all) { Ok(()) } else { Err("Could not save the calendar".into()) }
}

fn place(all: &mut Vec<Calendar>, was: Option<&Calendar>, calendar: Calendar) -> Result<(), String> {
    let at = was.and_then(|w| all.iter().position(|c| c.is(w)));
    if all.iter().enumerate().any(|(i, c)| Some(i) != at && c.is(&calendar)) { return Err("That calendar is already there".into()); }
    match at { Some(i) => all[i] = calendar, None => all.push(calendar) }
    Ok(())
}

/// Reads the calendar once, for its name and to see that it's there.
async fn check(mut calendar: Calendar) -> Result<Calendar, (Calendar, Trouble)> {
    let asked = calendar.clone();
    match gio::spawn_blocking(move || asked.fetch()).await.unwrap_or(Err(Trouble::Failed)) {
        Ok(text) => {
            calendar.name = calendars::name(&text).unwrap_or_default();
            Ok(calendar)
        }
        Err(e) => Err((calendar, e)),
    }
}

/// The dialog's fields. Its handlers share it, and it's gone once the dialog closes: they'd
/// keep each other, and the password, for good otherwise.
#[derive(Clone)]
struct Form {
    address: gtk::Entry,
    user: gtk::Entry,
    password: gtk::Entry,
    note: gtk::Label,
    go: gtk::Button,
    was: Option<Calendar>,
}

impl Form {
    fn fields(&self) -> [&gtk::Entry; 3] { [&self.address, &self.user, &self.password] }

    fn typed(&self) -> Calendar {
        // One pasted with its name and password in it counts as if they were typed.
        let mut c = Calendar::new(&self.address.text());
        if !self.user.text().trim().is_empty() { c.user = self.user.text().trim().to_string(); }
        if !self.password.text().is_empty() { c.password = self.password.text().to_string(); }
        if let Some(was) = self.was.as_ref().filter(|w| w.is(&c)) { c.name = was.name.clone(); }
        c
    }

    fn say(&self, text: &str, wrong: bool) {
        self.note.set_text(text);
        self.note.set_visible(!text.is_empty());
        if wrong { self.note.add_css_class("warn") } else { self.note.remove_css_class("warn") }
    }

    fn action(&self, anyway: bool) {
        self.go.set_label(match (self.was.is_some(), anyway) { (false, false) => "Add", (false, true) => "Add anyway", (true, false) => "Save", (true, true) => "Save anyway" });
    }

    fn busy(&self, on: bool) {
        self.go.set_sensitive(!on);
        for e in self.fields() { e.set_sensitive(!on); }
    }
}

/// Asks for an address, and a user name and password if it needs them.
fn ask(card: &gtk::Box, parent: Option<gtk::Window>, was: Option<Calendar>) {
    let content = ui::dialog_content(if was.is_some() { "Edit calendar" } else { "Add a calendar" }, "Leave the user name and password empty if it needs none.");
    let field = |hint: &str, text: &str| {
        let e = gtk::Entry::new();
        e.add_css_class("search");
        e.set_placeholder_text(Some(hint));
        e.update_property(&[gtk::accessible::Property::Label(hint)]);
        e.set_text(text);
        content.append(&e);
        e
    };
    let now = was.clone().unwrap_or_default();
    let address = field("Address", &now.address);
    let user = field("User name", &now.user);
    let password = field("Password", &now.password);
    password.set_visibility(false);
    password.set_input_purpose(gtk::InputPurpose::Password);
    password.set_secondary_icon_name(Some("view-reveal-symbolic"));
    password.connect_icon_press(|e, _| e.set_visibility(!gtk::prelude::EntryExt::is_visible(e)));
    let note = ui::text("", "sub");
    note.set_wrap(true);
    note.set_visible(false);
    content.append(&note);
    let (no, go) = ui::dialog_buttons(&content, "Cancel", "Add", "accent");
    let form = Form { address, user, password, note, go, was };
    form.action(false);
    let shared = Rc::new(RefCell::new(Some(form.clone())));
    let gone = shared.clone();
    let dialog = ui::present_dialog(parent, &content, form.address.upcast_ref(), move || { gone.take(); });
    let close = dialog.clone();
    no.connect_clicked(move |_| close.close());

    // What was tried and couldn't be read: asked for once more, it's kept as it is.
    let tried: Rc<RefCell<Option<Calendar>>> = Rc::default();
    for e in form.fields() {
        let (shared, tried) = (shared.clone(), tried.clone());
        e.connect_changed(move |_| {
            let Some(form) = shared.borrow().clone() else { return };
            tried.take();
            form.action(false);
            let c = form.typed();
            form.say(if c.open() && !c.password.is_empty() { "Without https, the password can be read on the way" } else { "" }, false);
        });
    }
    let card = card.downgrade();
    let submit = Rc::new(move || {
        let Some(form) = shared.borrow().clone().filter(|f| f.go.is_sensitive()) else { return };
        let c = form.typed();
        if let Some(problem) = c.problem() { form.say(problem, true); return; }
        let finish = { let (card, form, dialog) = (card.clone(), form.clone(), dialog.clone()); move |c: Calendar| {
            let Some(card) = card.upgrade() else { return };
            match put(&card, form.was.as_ref(), c) { Ok(()) => dialog.close(), Err(e) => form.say(&e, true) }
        } };
        if let Some(c) = tried.take().filter(|t| *t == c) { finish(c); return; }
        form.busy(true);
        form.say("Checking\u{2026}", false);
        let (shared, tried) = (shared.clone(), tried.clone());
        glib::spawn_future_local(async move {
            let result = check(c).await;
            // Closed meanwhile: nothing is added.
            if shared.borrow().is_none() { return; }
            form.busy(false);
            match result {
                Ok(c) => finish(c),
                Err((c, e)) => {
                    form.say(e.said(), true);
                    form.action(true);
                    tried.replace(Some(c));
                }
            }
        });
    });
    let ok = submit.clone();
    form.go.connect_clicked(move |_| ok());
    for e in form.fields() { let ok = submit.clone(); e.connect_activate(move |_| ok()); }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_calendar_is_there_once_and_keeps_its_place_when_edited() {
        let [a, b, c] = ["https://a/", "https://b/", "https://c/"].map(Calendar::new);
        let mut all = vec![a.clone(), b.clone()];
        assert!(place(&mut all, None, b.clone()).is_err());
        assert!(place(&mut all, Some(&a), b.clone()).is_err());
        place(&mut all, Some(&a), Calendar { user: "me".into(), password: "x".into(), ..a.clone() }).unwrap();
        assert!(all[0].user == "me" && all[1] == b);
        place(&mut all, None, a).unwrap();
        // Removed elsewhere while it was being edited, it's added.
        place(&mut all, Some(&Calendar::new("https://gone/")), c).unwrap();
        assert_eq!(all.len(), 4);
    }
}
