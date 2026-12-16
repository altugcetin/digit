use crate::app::App;
use kit::modes::{self, Modes};
use std::rc::Rc;

const USAGE: &str = "mode list | status | set NAME [--duration 30m|2h] | toggle [NAME] | off | wallpaper NAME";

fn duration(text: &str) -> Option<i64> {
    let (value, unit) = text.split_at_checked(text.len().checked_sub(1)?)?;
    let factor = match unit {
        "m" => 60,
        "h" => 3600,
        _ => return None,
    };
    value.parse::<i64>().ok().filter(|n| *n > 0)?.checked_mul(factor)
}

pub fn command(args: &[String]) -> String {
    let args: Vec<_> = args.iter().map(String::as_str).collect();
    let result = match args.as_slice() {
        ["list"] | ["status"] | [] => {
            let modes = match Modes::read(&kit::prefs::read()) {
                Ok(m) => m,
                Err(e) => return e,
            };
            return if args.first() == Some(&"list") {
                serde_json::json!(modes.profiles.iter().map(|m| &m.name).collect::<Vec<_>>())
                    .to_string()
            } else {
                let active = modes.current();
                serde_json::json!({"active":active.map(|m|&m.name),"until":active.and(modes.until),"automatic":modes.automatic})
                    .to_string()
            };
        }
        ["off"] => modes::edit(|m| m.select(None, None)),
        ["set", name] => modes::edit(|m| m.select(Some(name), None)),
        ["set", name, "--duration", time] => {
            let Some(until) = duration(time).and_then(|d| modes::now().checked_add(d)) else {
                return USAGE.into();
            };
            modes::edit(|m| m.select(Some(name), Some(until)))
        }
        ["toggle"] | ["toggle", _] => modes::edit(|m| m.toggle(args.get(1).copied())),
        _ => return USAGE.into(),
    };
    result.map_or_else(|e| e, |()| "ok".into())
}

/// How a mode stands, for its rows: "Until 18:00", "On", or what would turn it on.
pub fn state(modes: &Modes, mode: &modes::Mode) -> String {
    if modes.current() != Some(mode) {
        return mode.triggers.summary().unwrap_or_else(|| "Off".into());
    }
    let until = modes.until.and_then(|t| gtk::glib::DateTime::from_unix_local(t).ok()).and_then(|t| t.format("Until %H:%M").ok());
    match until {
        Some(t) => t.to_string(),
        None if modes.automatic => "On automatically".into(),
        None => "On".into(),
    }
}

// Renaming an active profile keeps the user's own toggles; switching profiles reapplies them.
fn switched(before: &Modes, next: &Modes) -> bool {
    match (before.current_raw(), next.current_raw()) {
        (Some(old), Some(new)) => old.name != new.name && next.profiles.iter().any(|p| p.name == old.name),
        (None, None) => false,
        _ => true,
    }
}

// Read the cached activation without checking the clock again: after the deadline
// we still need to know which overrides belonged to the outgoing profile.
pub fn apply(app: &Rc<App>, before: Option<&Modes>, next: &Modes) {
    changed();
    let old = before.and_then(Modes::current_raw);
    let new = next.current_raw();
    let base = |key: &str| kit::theme::state_dir().join(key).exists();
    let switched = before.is_some_and(|m| switched(m, next));
    if before.is_some() && old.and_then(|m| m.pins.as_ref()) != new.and_then(|m| m.pins.as_ref()) {
        crate::dock::mode_changed(app);
    }
    if before.is_some() && (old.and_then(|m| m.night) != new.and_then(|m| m.night)
        || switched && new.is_some_and(|m| m.night.is_some())) {
        crate::night::mode_changed(app);
    }
    let dnd = new.and_then(|m| m.dnd);
    let awake = new.and_then(|m| m.awake);
    if dnd != old.and_then(|m| m.dnd) || (switched && dnd.is_some()) {
        app.dnd.set(dnd.unwrap_or_else(|| base("dnd")));
    }
    if awake != old.and_then(|m| m.awake) || (switched && awake.is_some()) {
        crate::awake::temporary(app, awake.unwrap_or_else(|| base("awake")));
    }
    if app.cfg.wallpaper && app.wallpapers.mode_image(new.and_then(|m| m.wallpaper.clone())) && before.is_some() {
        crate::retheme(app);
    }
    if before.is_some() {
        for n in app.notches.borrow().iter() { n.restrip(); }
        if let Some(c) = app.control.borrow().as_ref() { c.changed(); }
    }
    if let Some(end) = next.until && before.and_then(|m| m.until) != Some(end) {
        let weak = Rc::downgrade(app);
        let wait = u32::try_from((end - modes::now()).max(0)).unwrap_or(u32::MAX);
        gtk::glib::timeout_add_seconds_local_once(wait, move || {
            let Some(app) = weak.upgrade() else { return };
            if app.prefs.borrow().modes.until != Some(end) { return; }
            if let Err(e) = modes::edit(|m| {
                if m.until == Some(end) { m.clear(); }
                Ok(())
            }) {
                eprintln!("digit: {e}");
            }
            app.apply_prefs(crate::config::Prefs::from(&crate::config::load()));
        });
    }
}

// Coalesce changes from clocks, devices and the compositor. A manual selection can race
// an asynchronous query, so evaluate again under the preferences lock before saving.
thread_local! {
    static EVENTS: (async_channel::Sender<()>, async_channel::Receiver<()>) = async_channel::bounded(1);
}

pub fn changed() {
    EVENTS.with(|(tx, _)| { let _ = tx.try_send(()); });
}

pub fn watch(app: &Rc<App>) {
    use gtk::glib;
    let weak = Rc::downgrade(app);
    let events = EVENTS.with(|(_, rx)| rx.clone());
    glib::spawn_future_local(async move {
        loop {
            if events.recv().await.is_err() { break; }
            let Some(app) = weak.upgrade() else { break };
            let mut modes = {
                let prefs = app.prefs.borrow();
                let m = &prefs.modes;
                if m.active.is_some() && !m.automatic { continue; }
                if !m.automatic && m.suppressed.is_none() && !m.profiles.iter().any(|p| p.triggers.enabled()) { continue; }
                m.clone()
            };
            let Some(time) = glib::DateTime::now_local().ok() else { continue };
            let mut c = modes::Context {
                minute: (time.hour() * 60 + time.minute()) as u16, day: time.day_of_week(),
                wifi: app.wifi_ssid.borrow().clone(),
                ..Default::default()
            };
            if modes.profiles.iter().any(|p| !p.triggers.apps.is_empty()) {
                let list = app.apps.list();
                for w in app.running.borrow().iter() {
                    if let Some(e) = app.apps.find(&w.app_id).and_then(|i| list.get(i)) { c.apps.push(e.id.clone()); }
                }
            }
            if modes.evaluate(&c) && let Err(e) = modes::edit(|m| { m.evaluate(&c); Ok(()) }) {
                eprintln!("digit: automatic mode: {e}");
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn renaming_a_live_mode_is_not_a_switch() {
        let mut before = Modes::default();
        before.select(Some("Work"), None).unwrap();
        let mut next = before.clone();
        next.rename("Work", "Writing").unwrap();
        assert!(!switched(&before, &next));
        let before = next.clone();
        next.select(Some("Personal"), None).unwrap();
        assert!(switched(&before, &next));
    }

    #[test]
    fn durations_are_positive_and_checked() {
        assert_eq!(duration("30m"), Some(1800));
        assert_eq!(duration("2h"), Some(7200));
        for bad in ["", "0m", "-2h", "2", "1s", "🕒", "9223372036854775807h"] {
            assert_eq!(duration(bad), None);
        }
    }

    #[test]
    fn commands_preserve_preferences_and_reject_invalid_edits() {
        if std::env::var_os("DIGIT_MODE_TEST").is_none() {
            let root = std::env::temp_dir().join(format!("digit-mode-{}", std::process::id()));
            std::fs::create_dir(&root).unwrap();
            let out = std::process::Command::new(std::env::current_exe().unwrap())
                .args(["--exact", "modes::tests::commands_preserve_preferences_and_reject_invalid_edits", "--nocapture"])
                .env("DIGIT_MODE_TEST", "1")
                .env("XDG_CONFIG_HOME", &root)
                .output()
                .unwrap();
            std::fs::remove_dir_all(root).unwrap();
            assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
            return;
        }
        let run = |args: &str| command(&args.split_whitespace().map(str::to_owned).collect::<Vec<_>>());
        kit::prefs::set("ui_accent", "#ff6b6b".into()).unwrap();
        assert_eq!(run("set gaming --duration 2h"), "ok");
        let config = kit::prefs::read();
        let modes = Modes::read(&config).unwrap();
        assert_eq!(modes.current().unwrap().awake, Some(true));
        assert!(modes.until.unwrap() > modes::now() + 7100);
        assert_ne!(run("set unknown"), "ok");
        assert_ne!(run("set work --duration 0h"), "ok");
        assert_eq!(kit::prefs::read(), config);
        assert_eq!(run("toggle Gaming"), "ok");
        assert!(Modes::read(&kit::prefs::read()).unwrap().current().is_none());
        assert_eq!(run("toggle"), "ok");
        assert!(run("status").contains("Gaming"));
        assert_eq!(run("off"), "ok");
        assert_eq!(kit::prefs::read()["ui_accent"].as_str(), Some("#ff6b6b"));
        let broken = "modes = [";
        std::fs::write(kit::prefs::path(), broken).unwrap();
        assert_ne!(run("set work"), "ok");
        assert_eq!(std::fs::read_to_string(kit::prefs::path()).unwrap(), broken);
    }
}
