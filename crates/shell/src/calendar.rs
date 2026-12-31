mod ics;

use crate::app::App;
use gtk::{gio, glib, prelude::*};
use std::cell::{Cell, RefCell};
use kit::calendars::Calendar;
use std::rc::Rc;
use std::time::Duration;

#[derive(Clone)]
pub struct Day {
    pub start: i64,
    pub number: i32,
    pub letter: String,
    pub weekday: i32,
    pub today: bool,
}

#[derive(Clone)]
pub struct Event {
    pub start: i64,
    pub end: i64,
    pub all_day: bool,
    pub title: String,
}

thread_local! {
    static CALENDARS: RefCell<Calendars> = const { RefCell::new(Calendars { sources: Vec::new(), shown: 0..0, events: Vec::new() }) };
    static LOADED: Cell<Option<i64>> = const { Cell::new(None) };
    /// Counts the downloads, so one that was overtaken stops.
    static TURN: Cell<u64> = const { Cell::new(0) };
}

/// How far around a day that's asked for events are worked out at once.
const AROUND: i64 = 200 * 86_400;

struct Calendars {
    /// Each subscription with what it last said.
    sources: Vec<(Calendar, Vec<ics::Series>)>,
    /// The time `events` holds everything for.
    shown: std::ops::Range<i64>,
    events: Vec<Event>,
}

impl Calendars {
    /// Events between two times; a day far off is worked out when it's looked at.
    fn between(&mut self, start: i64, end: i64) -> Vec<Event> {
        if start < self.shown.start || end > self.shown.end {
            self.shown = start - AROUND..end + AROUND;
            self.events = ics::between(self.sources.iter().flat_map(|(_, s)| s), &self.shown);
        }
        self.events.iter().filter(|ev| ev.start < end && ev.end > start).cloned().collect()
    }

    fn keep(&mut self, source: &Calendar, series: Vec<ics::Series>) {
        if let Some(kept) = self.sources.iter_mut().find(|(s, _)| s == source) { kept.1 = series; }
        self.shown = 0..0;
    }

    /// Takes on a new list, with what's known of the calendars that stay.
    fn follow(&mut self, list: &[Calendar]) {
        let mut before = std::mem::take(&mut self.sources);
        self.sources = list.iter().map(|c| {
            let known = before.iter_mut().find(|(s, _)| s.is(c)).map(|(_, series)| std::mem::take(series));
            (c.clone(), known.unwrap_or_default())
        }).collect();
        self.shown = 0..0;
    }
}

pub fn month(day: &Day) -> String {
    glib::DateTime::from_unix_local(day.start).ok().and_then(|d| d.format("%b").ok()).map(|s| s.to_string()).unwrap_or_default()
}

pub fn week(shift: i32) -> Vec<Day> {
    let Ok(now) = glib::DateTime::now_local() else { return Vec::new() };
    let Ok(midnight) = glib::DateTime::from_local(now.year(), now.month(), now.day_of_month(), 0, 0, 0.0) else { return Vec::new() };
    (-3..=3)
        .filter_map(|i| {
            let d = midnight.add_days(i + shift).ok()?;
            Some(Day {
                start: d.to_unix(),
                number: d.day_of_month(),
                letter: d.format("%a").ok()?.chars().next()?.to_uppercase().collect(),
                weekday: d.day_of_week(),
                today: i + shift == 0,
            })
        })
        .collect()
}

pub fn label(day: &Day) -> String {
    glib::DateTime::from_unix_local(day.start).ok().and_then(|d| d.format("%a").ok()).map(|s| s.to_uppercase()).unwrap_or_default()
}

pub fn name(day: &Day) -> String {
    glib::DateTime::from_unix_local(day.start).ok().and_then(|d| d.format("%A").ok()).map(|s| s.to_string()).unwrap_or_default()
}

pub fn on(day: &Day) -> Vec<Event> {
    at(day.start)
}

pub fn at(start: i64) -> Vec<Event> {
    let end = glib::DateTime::from_unix_local(start).ok().and_then(|d| d.add_days(1).ok()).map_or(start + 86_400, |d| d.to_unix());
    let mut list: Vec<Event> = CALENDARS.with(|c| c.borrow_mut().between(start, end));
    list.sort_by_key(|e| (!e.all_day, e.start));
    list
}

/// How wide the times beside events may get.
pub fn time_room() -> f64 {
    if kit::clock::twelve() { 64.0 } else { 52.0 }
}

/// How old calendars get before they're asked for again, and how soon after one was missed.
const STALE: i64 = 15 * 60 * 1_000_000;
const RETRY: i64 = 60 * 1_000_000;

fn stale(now: i64, loaded: Option<i64>) -> bool {
    loaded.is_none_or(|loaded| now.saturating_sub(loaded) > STALE)
}

/// Downloads the calendars again if it's been a while.
pub fn refresh(app: &Rc<App>) {
    let now = glib::monotonic_time();
    if !stale(now, LOADED.get()) || app.prefs.borrow().calendars.is_empty() {
        return;
    }
    LOADED.set(Some(now));
    let sources = kit::calendars::of(&app.prefs.borrow().calendars);
    let turn = TURN.get() + 1;
    TURN.set(turn);
    CALENDARS.with(|c| c.borrow_mut().follow(&sources));
    let weak = Rc::downgrade(app);
    glib::spawn_future_local(async move {
        let mut missed = false;
        for source in sources {
            let asked = source.clone();
            let read = gio::spawn_blocking(move || asked.fetch().map(|text| ics::parse(&text))).await;
            // The list may have changed meanwhile, and is being read anew.
            if TURN.get() != turn { return; }
            // One that can't be reached keeps what it said before.
            let Ok(Ok(series)) = read else { missed = true; continue };
            CALENDARS.with(|c| c.borrow_mut().keep(&source, series));
            let Some(app) = weak.upgrade() else { return };
            app.redraw();
        }
        if missed { LOADED.set(Some(now - STALE + RETRY)); }
    });
}

/// Follows a change to the list or its passwords; before the first look there's nothing to do.
pub fn changed(app: &Rc<App>) {
    if LOADED.get().is_none() { return; }
    let sources = kit::calendars::of(&app.prefs.borrow().calendars);
    if CALENDARS.with(|c| c.borrow().sources.iter().map(|s| &s.0).eq(&sources)) { return; }
    CALENDARS.with(|c| c.borrow_mut().follow(&sources));
    LOADED.set(None);
    TURN.set(TURN.get() + 1);
    app.redraw();
    refresh(app);
}

/// Notices a password that changes: config.toml doesn't.
pub fn watch(app: &Rc<App>) {
    let file = kit::calendars::path();
    let Some(dir) = file.parent() else { return };
    let _ = std::fs::create_dir_all(dir);
    let Ok(monitor) = gio::File::for_path(dir).monitor_directory(gio::FileMonitorFlags::WATCH_MOVES, gio::Cancellable::NONE) else { return };
    let weak = Rc::downgrade(app);
    let pending = Rc::new(std::cell::Cell::new(false));
    monitor.connect_changed(move |_, one, other, _| {
        let ours = |f: &gio::File| f.path().is_some_and(|p| p == file);
        if !ours(one) && !other.is_some_and(ours) || pending.replace(true) { return; }
        let (weak, pending) = (weak.clone(), pending.clone());
        glib::timeout_add_local_once(Duration::from_millis(200), move || {
            pending.set(false);
            if let Some(app) = weak.upgrade() { changed(&app); }
        });
    });
    app.kept.borrow_mut().push(monitor.upcast());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn refreshes_unloaded_and_expired_calendar() {
        assert!(stale(0, None));
        assert!(!stale(900_000_000, Some(0)));
        assert!(stale(900_000_001, Some(0)));
        assert!(!stale(0, Some(1)));
        assert!(stale(i64::MAX, Some(i64::MIN)));
    }

    #[test]
    fn a_calendar_keeps_its_events_until_it_says_otherwise() {
        let read = |title: &str| ics::parse(&format!("BEGIN:VCALENDAR\nBEGIN:VEVENT\nDTSTART:20260105T090000Z\nRRULE:FREQ=YEARLY\nSUMMARY:{title}\nEND:VEVENT\nEND:VCALENDAR"));
        let mut all = Calendars { sources: Vec::new(), shown: 0..0, events: Vec::new() };
        // 5 January of 2027 and of 2036, at 9 in the morning.
        let titles = |all: &mut Calendars, at: i64| all.between(at, at + 60).into_iter().map(|e| e.title).collect::<Vec<_>>().join(" ");
        let (soon, later) = (1_799_139_600, 2_083_136_400);
        assert_eq!(titles(&mut all, soon), "");
        let [a, b] = ["https://a/", "https://b/"].map(Calendar::new);
        all.follow(&[a.clone(), b.clone()]);
        all.keep(&a, read("A"));
        all.keep(&b, read("B"));
        assert_eq!((titles(&mut all, soon), titles(&mut all, later), titles(&mut all, soon)), ("A B".into(), "A B".into(), "A B".into()));
        all.keep(&a, read("C"));
        assert_eq!(titles(&mut all, soon), "C B");
        let a = Calendar { password: "new".into(), ..a };
        all.follow(&[b.clone(), a]);
        assert_eq!(titles(&mut all, soon), "B C", "a new password keeps what's known");
        all.follow(&[b]);
        assert_eq!(titles(&mut all, soon), "B");
    }
}
