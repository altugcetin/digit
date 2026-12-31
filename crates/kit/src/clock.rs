//! How a time of day is written: on 24 hours or on 12, as the clock in the menu bar is.

use gtk::glib;
use std::sync::atomic::{AtomicBool, Ordering};

pub const HOURS_24: &str = "%H:%M";
pub const HOURS_12: &str = "%-I:%M %p";

static TWELVE: AtomicBool = AtomicBool::new(false);

/// Which of the two the clock `format` goes with; it may be written by hand in config.toml.
pub fn plain(format: &str) -> &'static str {
    if ["I", "l", "p", "P", "r"].iter().any(|c| format.contains(&format!("%{c}")) || format.contains(&format!("%-{c}"))) { HOURS_12 } else { HOURS_24 }
}

/// Writes times from here on as the clock `format` does.
pub fn follow(format: &str) {
    TWELVE.store(plain(format) == HOURS_12, Ordering::Relaxed);
}

/// [`follow`] the clock chosen in the preferences `t`.
pub fn follow_prefs(t: &toml::Table) {
    follow(&crate::prefs::text(t, "clock", HOURS_24));
}

pub fn twelve() -> bool {
    TWELVE.load(Ordering::Relaxed)
}

/// The format times are written in now.
pub fn format() -> &'static str {
    if twelve() { HOURS_12 } else { HOURS_24 }
}

pub fn time(at: &glib::DateTime) -> String {
    at.format(format()).map(|s| s.to_string()).unwrap_or_default()
}

/// The local time of the unix time `at`.
pub fn unix(at: i64) -> String {
    glib::DateTime::from_unix_local(at).map(|d| time(&d)).unwrap_or_default()
}

/// The time `m` minutes into a day.
pub fn minutes(m: u16) -> String {
    glib::DateTime::from_utc(2000, 1, 1, (m / 60 % 24).into(), (m % 60).into(), 0.0).map(|d| time(&d)).unwrap_or_default()
}

/// A time stored as "HH:MM"; anything else stays as it is.
pub fn stored(text: &str) -> String {
    let at = text.trim().split_once(':').and_then(|(h, m)| Some((h.parse::<u16>().ok()?, m.parse::<u16>().ok()?)));
    at.filter(|(h, m)| *h < 24 && *m < 60).map_or_else(|| text.to_string(), |(h, m)| minutes(h * 60 + m))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_handwritten_clock_goes_with_the_side_it_is_on() {
        for f in [HOURS_24, "%H:%M:%S", "%R", ""] { assert_eq!(plain(f), HOURS_24, "{f}"); }
        for f in [HOURS_12, "%I:%M %p", "%l.%M", "%-I:%M"] { assert_eq!(plain(f), HOURS_12, "{f}"); }
    }

    #[test]
    fn twelve_hour_times_have_no_leading_zero() {
        let at = |h| glib::DateTime::from_utc(2026, 12, 31, h, 5, 0.0).unwrap().format(HOURS_12).unwrap().to_string();
        assert!(at(0).starts_with("12:05 ") && at(17).starts_with("5:05 "), "{} {}", at(0), at(17));
    }

    #[test]
    fn stored_times_are_read_and_others_are_kept() {
        assert_eq!(minutes(545), "09:05");
        assert_eq!(stored("7:30"), "07:30");
        for odd in ["", "25:00", "late"] { assert_eq!(stored(odd), odd); }
    }
}
