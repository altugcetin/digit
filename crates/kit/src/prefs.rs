use std::path::PathBuf;

pub fn path() -> PathBuf {
    gtk::glib::user_config_dir().join("digit/config.toml")
}

fn backup() -> PathBuf {
    path().with_extension("toml.last-good")
}

type Loaded = (crate::config::Config, toml::Table);

fn parse(bytes: &[u8]) -> Result<Loaded, String> {
    let text = std::str::from_utf8(bytes).map_err(|_| "Invalid UTF-8 in config.toml".to_owned())?;
    let invalid = |e: toml::de::Error| {
        let line = e.span().map(|span| format!(" on line {}", text.as_bytes()[..span.start.min(text.len())].iter().filter(|&&b| b == b'\n').count() + 1)).unwrap_or_default();
        format!("Invalid config.toml{line}")
    };
    Ok((toml::from_str(text).map_err(invalid)?, text.parse().map_err(invalid)?))
}

fn current(snapshot: bool) -> Option<Loaded> {
    match std::fs::read(path()) {
        Ok(bytes) => if let Ok(settings) = parse(&bytes) {
            if snapshot && std::fs::read(backup()).ok().as_deref() != Some(&bytes) {
                if let Err(e) = remember(&bytes) {
                    eprintln!("digit: could not back up config.toml: {e}");
                }
            }
            return Some(settings);
        },
        // A missing file is a fresh start, including an intentional reset.
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Some(Default::default()),
        Err(_) => {}
    }
    parse(&std::fs::read(backup()).ok()?).ok()
}

fn remember(bytes: &[u8]) -> Result<(), String> {
    let _lock = lock()?;
    if std::fs::read(path()).map_err(|e| e.to_string())? == bytes {
        crate::atomic::write_mode(&backup(), bytes, 0o600).map_err(|e| e.to_string())?;
    }
    Ok(())
}

/// Snapshot only on shell loads. Ordinary reads, including session generation, are read-only.
pub fn load() -> Option<Loaded> {
    current(true)
}

pub(crate) fn usable() -> bool {
    current(false).is_some()
}

pub fn read() -> toml::Table {
    current(false).map(|(_, table)| table).unwrap_or_default()
}

fn status(file: PathBuf) -> &'static str {
    match std::fs::read(file) {
        Ok(bytes) if parse(&bytes).is_ok() => "valid",
        Ok(_) => "invalid",
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => "missing",
        Err(_) => "unreadable",
    }
}

pub(crate) fn diagnostics() -> [(&'static str, &'static str); 2] {
    [("config.toml", status(path())), ("config.toml.last-good", status(backup()))]
}

/// Bind a restore action to the two files the user was notified about.
#[derive(Clone, PartialEq)]
pub struct Recovery {
    broken: Vec<u8>,
    good: Vec<u8>,
}

impl Recovery {
    pub fn available() -> Option<Self> {
        let broken = std::fs::read(path()).ok()?;
        let good = std::fs::read(backup()).ok()?;
        if parse(&broken).is_ok() || parse(&good).is_err() || path().is_symlink() {
            return None;
        }
        Some(Self { broken, good })
    }

    pub fn restore(&self) -> Result<(), String> {
        use std::io::Write;
        use std::os::unix::fs::OpenOptionsExt;
        let _lock = lock()?;
        if Self::available().as_ref() != Some(self) {
            return Err("Settings changed. Check config.toml again.".into());
        }
        let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_nanos();
        let archive = path().with_extension(format!("toml.broken-{stamp}"));
        let mut file = std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600)
            .open(&archive).map_err(|e| e.to_string())?;
        if let Err(e) = file.write_all(&self.broken).and_then(|()| file.sync_all()) {
            let _ = std::fs::remove_file(archive);
            return Err(e.to_string());
        }
        if std::fs::read(path()).ok().as_ref() != Some(&self.broken) || path().is_symlink() {
            return Err("Settings changed. Check config.toml again.".into());
        }
        crate::atomic::write_mode(&path(), &self.good, 0o600).map_err(|e| e.to_string())
    }
}

pub fn text(t: &toml::Table, key: &str, fallback: &str) -> String {
    t.get(key).and_then(|v| v.as_str()).unwrap_or(fallback).to_string()
}

pub fn flag(t: &toml::Table, key: &str, fallback: bool) -> bool {
    t.get(key).and_then(|v| v.as_bool()).unwrap_or(fallback)
}

pub const DESKTOP_FOLDER_PREVIEW: (&str, bool) = ("desktop_folder_preview", true);
pub const DESKTOP_THUMBNAILS: (&str, bool) = ("desktop_thumbnails", true);
/// Wallpapers are looked for in the folders inside the wallpaper folder too.
pub const WALL_SUBFOLDERS: (&str, bool) = ("wall_subfolders", false);
/// Hyprland moves windows and workspaces on springs instead of curves.
pub const HYPR_SPRINGS: (&str, bool) = ("hypr_springs", false);
/// What the recorder records besides the picture.
pub const REC_SYSTEM: (&str, bool) = ("rec_system_audio", true);
pub const REC_MIC: (&str, bool) = ("rec_mic", false);
/// The notch says when a recording, the replay or a stream starts.
pub const REC_NOTICE: (&str, bool) = ("rec_notice", true);
pub const PICKER_STYLE: &str = "picker_style";

/// How the wallpaper picker shows its pictures: "rectangle" or "slanted" in a row, "grid", "fan",
/// "filmstrip" or "deck". The grid used to be a switch of its own.
pub fn picker_style(t: &toml::Table) -> String {
    text(t, PICKER_STYLE, if flag(t, "picker_grid", false) { "grid" } else { "rectangle" })
}

pub fn number(t: &toml::Table, key: &str, fallback: f64) -> f64 {
    t.get(key).and_then(|v| v.as_float().or_else(|| v.as_integer().map(|i| i as f64))).unwrap_or(fallback)
}

pub fn list(t: &toml::Table, key: &str) -> Vec<String> {
    t.get(key).and_then(|v| v.as_array()).map(|a| a.iter().filter_map(|x| x.as_str().map(str::to_string)).collect()).unwrap_or_default()
}

/// The settings file for changing it: an error rather than an empty table when it exists but
/// doesn't parse, so a typo never gets every setting overwritten.
fn for_writing() -> Result<toml::Table, String> {
    match std::fs::read_to_string(path()) {
        Ok(text) => parse(text.as_bytes()).map(|(_, table)| table).map_err(|e| format!("{} has an error, so nothing was saved: {e}", path().display())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(toml::Table::new()),
        Err(e) => Err(format!("{} could not be read, so nothing was saved: {e}", path().display())),
    }
}

/// Reports a broken or unreadable settings file without changing it.
pub fn problem() -> Option<String> {
    let text = match std::fs::read_to_string(path()) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return None,
        Err(e) => return Some(format!("Can't read config.toml: {e}")),
    };
    parse(text.as_bytes()).err()
}

fn write(table: &toml::Table) -> Result<(), String> {
    let body = toml::to_string_pretty(table).map_err(|e| e.to_string())?;
    // A bad value supplied by a caller must not invalidate the next launch.
    toml::from_str::<crate::config::Config>(&body).map_err(|_| "Invalid settings. Nothing was saved.".to_owned())?;
    crate::atomic::write_mode(&path(), body.as_bytes(), 0o600).map_err(|e| e.to_string())
}

pub fn set(key: &str, value: toml::Value) -> Result<(), String> {
    set_many(&[(key, value)])
}

/// Save related values together, preserving the old file if any part cannot be written.
pub fn set_many(values: &[(&str, toml::Value)]) -> Result<(), String> {
    update(|table| {
        let mut changed = false;
        for (key, value) in values {
            if table.get(*key) != Some(value) {
                table.insert((*key).into(), value.clone());
                changed = true;
            }
        }
        changed
    })
}

pub fn unset(key: &str) -> Result<(), String> {
    update(|table| table.remove(key).is_some())
}

/// Changes the settings in one locked read and write: `change` gets the file as it is now and
/// says whether it changed it. Use it, not `read` then `set`, whenever the new value is made from
/// the old one, or a change another program made in between is lost.
pub fn edit(change: impl FnOnce(&mut toml::Table) -> bool) -> Result<(), String> {
    update(change)
}

/// Changes the table under `key` (such as the wallpaper of each screen) as [`edit`] does. A
/// table left empty removes the key.
pub fn update_table(key: &str, change: impl FnOnce(&mut toml::Table)) -> Result<(), String> {
    update(|prefs| {
        let mut table = prefs.get(key).and_then(toml::Value::as_table).cloned().unwrap_or_default();
        change(&mut table);
        let next = (!table.is_empty()).then_some(toml::Value::Table(table));
        if prefs.get(key) == next.as_ref() {
            return false;
        }
        match next {
            Some(value) => prefs.insert(key.to_string(), value),
            None => prefs.remove(key),
        };
        true
    })
}

fn lock() -> Result<std::fs::File, String> {
    let file = path();
    if let Some(dir) = file.parent() {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    // Lock a stable sibling: the config inode is replaced by every successful write.
    let lock = std::fs::OpenOptions::new().read(true).write(true).create(true).truncate(false)
        .open(file.with_extension("toml.lock")).map_err(|e| e.to_string())?;
    lock.lock().map_err(|e| e.to_string())?;
    Ok(lock)
}

fn update(change: impl FnOnce(&mut toml::Table) -> bool) -> Result<(), String> {
    let _lock = lock()?;
    let mut table = for_writing()?;
    if change(&mut table) { write(&table) } else { Ok(()) }
}

pub fn home(path: &str) -> PathBuf {
    match path.strip_prefix("~/") {
        Some(rest) => gtk::glib::home_dir().join(rest),
        None if path == "~" => gtk::glib::home_dir(),
        None => PathBuf::from(path),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recovery_preserves_raw_files_and_rejects_stale_actions() {
        use std::fs;
        use std::os::unix::fs::PermissionsExt;
        if std::env::var_os("DIGIT_RECOVERY_TEST").is_none() {
            let root = std::env::temp_dir().join(format!("digit-recovery-{}", std::process::id()));
            fs::create_dir(&root).unwrap();
            let out = std::process::Command::new(std::env::current_exe().unwrap())
                .args(["--exact", "prefs::tests::recovery_preserves_raw_files_and_rejects_stale_actions", "--nocapture"])
                .env("DIGIT_RECOVERY_TEST", "1").env("XDG_CONFIG_HOME", &root).output().unwrap();
            fs::remove_dir_all(root).unwrap();
            assert!(out.status.success(), "{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
            return;
        }

        assert!(load().unwrap().1.is_empty());
        assert!(!backup().exists());
        assert!(set("font", 42.into()).is_err());
        assert!(!path().exists());
        let good = "# keep this comment\nfont = 'Saved'\nhypr_tiling = 'master'\nextra = 123\n";
        fs::create_dir_all(path().parent().unwrap()).unwrap();
        fs::write(path(), good).unwrap();
        assert_eq!(load().unwrap().0.font, "Saved");
        assert_eq!(fs::metadata(backup()).unwrap().permissions().mode() & 0o777, 0o600);
        for broken in [b"font = 42".as_slice(), b"font = [", b"font = \xff"] {
            fs::write(path(), broken).unwrap();
            assert_eq!(load().unwrap().0.font, "Saved");
            assert_eq!(read()["hypr_tiling"].as_str(), Some("master"));
            assert_eq!(diagnostics()[0].1, "invalid");
            assert_eq!(diagnostics()[1].1, "valid");
            assert!(set("font", "New".into()).is_err());
            assert_eq!(fs::read(path()).unwrap(), broken);
            let action = Recovery::available().unwrap();
            fs::write(path(), "font = 'Fixed'").unwrap();
            assert!(action.restore().is_err());
            assert_eq!(read()["font"].as_str(), Some("Fixed"));
            fs::write(path(), broken).unwrap();
            action.restore().unwrap();
            assert_eq!(fs::read_to_string(path()).unwrap(), good);
            assert!(fs::read_dir(path().parent().unwrap()).unwrap().flatten().any(|entry| {
                entry.file_name().to_string_lossy().starts_with("config.toml.broken-") && fs::read(entry.path()).unwrap() == broken
            }));
        }
        fs::remove_file(path()).unwrap();
        assert!(read().is_empty());
        fs::write(path(), "font = 42").unwrap();
        let stale = Recovery::available().unwrap();
        fs::write(backup(), "font = false").unwrap();
        assert!(load().is_none());
        assert!(Recovery::available().is_none());
        assert!(stale.restore().is_err());
        assert_eq!(fs::read_to_string(path()).unwrap(), "font = 42");
    }

    #[test]
    fn concurrent_writers_preserve_every_key() {
        const CASE: &str = "prefs::tests::concurrent_writers_preserve_every_key";
        if std::env::var_os("DIGIT_PREFS_CONCURRENT_TEST").is_some() {
            let barrier = std::sync::Arc::new(std::sync::Barrier::new(16));
            let threads: Vec<_> = (0..16).map(|i| {
                let barrier = barrier.clone();
                std::thread::spawn(move || {
                    barrier.wait();
                    for value in 0..8 {
                        set(&format!("key_{i}"), value.into()).unwrap();
                        // Every writer's entry in one shared table survives the others'.
                        update_table("screens", |t| {
                            t.insert(format!("screen_{i}"), value.into());
                        })
                        .unwrap();
                    }
                })
            }).collect();
            for thread in threads {
                thread.join().unwrap();
            }
            let table = read();
            for i in 0..16 {
                assert_eq!(table.get(&format!("key_{i}")).and_then(toml::Value::as_integer), Some(7));
                assert_eq!(table.get("screens").and_then(|t| t.get(format!("screen_{i}"))).and_then(toml::Value::as_integer), Some(7));
            }
            // A table left empty goes.
            update_table("screens", toml::Table::clear).unwrap();
            assert!(!read().contains_key("screens"));
            unset("key_0").unwrap();
            assert!(!read().contains_key("key_0"));
            assert_eq!(read().len(), 15);
            // A failed rename must not leave a temporary file behind.
            std::fs::remove_file(path()).unwrap();
            std::fs::create_dir(path()).unwrap();
            assert!(write(&table).is_err());
            assert!(std::fs::read_dir(path().parent().unwrap()).unwrap().all(|e| !e.unwrap().file_name().to_string_lossy().ends_with(".new")));
            return;
        }
        let root = std::env::temp_dir().join(format!("digit-prefs-concurrent-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        let out = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", CASE, "--nocapture"]).env("DIGIT_PREFS_CONCURRENT_TEST", "1").env("XDG_CONFIG_HOME", &root).output().unwrap();
        std::fs::remove_dir_all(root).unwrap();
        assert!(out.status.success(), "{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    }

    #[test]
    fn writes_preserve_unreadable_and_broken_settings() {
        const CASE: &str = "prefs::tests::writes_preserve_unreadable_and_broken_settings";
        if std::env::var_os("DIGIT_PREFS_TEST").is_some() {
            assert!(problem().is_none());
            set("answer", 42.into()).unwrap();
            assert_eq!(read().get("answer").and_then(toml::Value::as_integer), Some(42));
            assert!(problem().is_none());
            set_many(&[("hypr_tiling", "master".into()), ("hypr_window_anim", "popin".into())]).unwrap();
            let prefs = read();
            assert_eq!(text(&prefs, "hypr_tiling", ""), "master");
            assert_eq!(text(&prefs, "hypr_window_anim", ""), "popin");
            for body in [b"answer = 42\n\xff".as_slice(), b"answer = 42\nbroken = [".as_slice()] {
                std::fs::write(path(), body).unwrap();
                assert!(set("answer", 43.into()).is_err());
                assert!(unset("answer").is_err());
                assert!(set_many(&[("hypr_tiling", "dwindle".into()), ("hypr_window_anim", "slide".into())]).is_err());
                assert!(problem().is_some());
                if body.is_ascii() {
                    assert!(problem().unwrap().contains("line 2"));
                }
                assert_eq!(std::fs::read(path()).unwrap(), body);
                assert!(!path().with_extension("toml.new").exists());
            }
            std::fs::remove_file(path()).unwrap();
            std::fs::create_dir(path()).unwrap();
            assert!(problem().is_some());
            assert!(set("answer", 43.into()).is_err());
            return;
        }
        let root = std::env::temp_dir().join(format!("digit-prefs-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        let out = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", CASE, "--nocapture"]).env("DIGIT_PREFS_TEST", "1").env("XDG_CONFIG_HOME", &root).output().unwrap();
        std::fs::remove_dir_all(root).unwrap();
        assert!(out.status.success(), "{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    }
}
