mod ics;

use crate::app::App;
use gtk::{gio, glib, prelude::*};
use std::cell::RefCell;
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
    static LOADED: RefCell<Option<i64>> = const { RefCell::new(None) };
}

/// How far around a day that's asked for events are worked out at once.
const AROUND: i64 = 200 * 86_400;

struct Calendars {
    /// Each subscription with what it last said.
    sources: Vec<(String, Vec<ics::Series>)>,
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

    fn keep(&mut self, source: &str, series: Vec<ics::Series>) {
        match self.sources.iter_mut().find(|(s, _)| s == source) {
            Some(kept) => kept.1 = series,
            None => self.sources.push((source.to_string(), series)),
        }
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

pub fn refresh(app: &Rc<App>) {
    let now = glib::monotonic_time();
    let stale = LOADED.with(|l| stale(now, *l.borrow()));
    if !stale || app.cfg.calendars.is_empty() {
        return;
    }
    LOADED.with(|l| *l.borrow_mut() = Some(now));
    let sources = app.cfg.calendars.clone();
    let weak = Rc::downgrade(app);
    glib::spawn_future_local(async move {
        let mut missed = false;
        for source in sources {
            let text = if source.starts_with("http://") || source.starts_with("https://") || source.starts_with("webcal://") {
                fetch(&source.replacen("webcal://", "https://", 1)).await
            } else {
                let path = if let Some(rest) = source.strip_prefix("~/") { glib::home_dir().join(rest) } else { source.clone().into() };
                gio::File::for_path(path).load_contents_future().await.ok().map(|(b, _)| String::from_utf8_lossy(&b).into_owned())
            };
            let read = match text {
                Some(text) => gio::spawn_blocking(move || ics::parse(&text)).await.ok().flatten(),
                None => None,
            };
            // One that can't be reached keeps what it said before.
            let Some(series) = read else { missed = true; continue };
            CALENDARS.with(|c| c.borrow_mut().keep(&source, series));
            let Some(app) = weak.upgrade() else { return };
            app.redraw();
        }
        if missed { LOADED.with(|l| *l.borrow_mut() = Some(now - STALE + RETRY)); }
    });
}

fn curl(url: &str) -> [&str; 18] {
    ["curl", "--disable", "--silent", "--show-error", "--fail", "--location", "--max-redirs", "10", "--proto", "=http,https", "--proto-redir", "=http,https", "--max-time", "20", "--max-filesize", "20000000", "--url", url]
}

async fn fetch(url: &str) -> Option<String> {
    let argv = curl(url).map(std::ffi::OsStr::new);
    let process = crate::child::spawn(&argv, gio::SubprocessFlags::STDOUT_PIPE | gio::SubprocessFlags::STDERR_SILENCE).ok()?;
    let timeout = glib::timeout_future(Duration::from_secs(25));
    let read = process.communicate_utf8_future(None);
    futures_util::pin_mut!(timeout, read);
    match futures_util::future::select(read, timeout).await {
        futures_util::future::Either::Left((Ok((out, _)), _)) => out.map(|s| s.to_string()),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn calendars_download_over_http_only_with_limits() {
        let argv = curl("-o/home/a/.bashrc");
        assert_eq!(&argv[argv.len() - 2..], ["--url", "-o/home/a/.bashrc"]);
        assert!(argv.windows(2).any(|w| w == ["--proto", "=http,https"]) && argv.windows(2).any(|w| w == ["--proto-redir", "=http,https"]));
        assert!(argv.contains(&"--disable") && argv.contains(&"--max-filesize"));
    }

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
        let read = |title: &str| ics::parse(&format!("BEGIN:VCALENDAR\nBEGIN:VEVENT\nDTSTART:20260105T090000Z\nRRULE:FREQ=YEARLY\nSUMMARY:{title}\nEND:VEVENT\nEND:VCALENDAR")).unwrap();
        let mut all = Calendars { sources: Vec::new(), shown: 0..0, events: Vec::new() };
        // 5 January of 2027 and of 2036, at 9 in the morning.
        let titles = |all: &mut Calendars, at: i64| all.between(at, at + 60).into_iter().map(|e| e.title).collect::<Vec<_>>().join(" ");
        let (soon, later) = (1_799_139_600, 2_083_136_400);
        assert_eq!(titles(&mut all, soon), "");
        all.keep("a", read("A"));
        all.keep("b", read("B"));
        assert_eq!((titles(&mut all, soon), titles(&mut all, later), titles(&mut all, soon)), ("A B".into(), "A B".into(), "A B".into()));
        all.keep("a", read("C"));
        assert_eq!(titles(&mut all, soon), "C B");
    }
}
