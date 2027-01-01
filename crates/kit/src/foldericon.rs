//! The icon a folder was given, kept in its own `.directory` file as KDE does, so Dolphin and
//! Files show the same color. Only the name is kept (`Icon=folder-red`); each draws its own.

use gtk::{gio, glib, prelude::*};
use std::io;
use std::path::{Path, PathBuf};

const FILE: &str = ".directory";
const GROUP: &str = "[Desktop Entry]";
/// How KDE's file managers tell each other that files look different now.
const NOTIFY: &str = "org.kde.KDirNotify";

/// The value of `line` if it sets the icon.
fn value(line: &str) -> Option<&str> {
    let (key, value) = line.split_once('=')?;
    (key.trim() == "Icon").then(|| value.trim())
}

/// What `text` names as the icon.
fn named(text: &str) -> Option<&str> {
    let mut inside = false;
    for line in text.lines() {
        if line.starts_with('[') {
            inside = line.trim_end() == GROUP;
        } else if inside && let Some(icon) = value(line).filter(|v| !v.is_empty()) {
            return Some(icon);
        }
    }
    None
}

/// `text` naming `icon`, or none, and otherwise as it was; None once nothing is left in it.
fn renamed(text: &str, icon: Option<&str>) -> Option<String> {
    let mut lines: Vec<String> = Vec::new();
    let (mut inside, mut set) = (false, icon.is_none());
    for line in text.lines() {
        if line.starts_with('[') {
            inside = line.trim_end() == GROUP;
        } else if inside && value(line).is_some() {
            continue;
        }
        lines.push(line.to_string());
        if inside && !set && let Some(icon) = icon {
            lines.push(format!("Icon={icon}"));
            set = true;
        }
    }
    if !set && let Some(icon) = icon {
        if lines.last().is_some_and(|l| !l.trim().is_empty()) {
            lines.push(String::new());
        }
        lines.push(GROUP.into());
        lines.push(format!("Icon={icon}"));
    }
    let says = |l: &String| !l.trim().is_empty() && !l.starts_with('[');
    lines.iter().any(says).then(|| lines.join("\n") + "\n")
}

/// The file's text, empty when there is none. Only a plain file counts: a folder from elsewhere
/// may hold a link or a pipe under that name.
fn text(file: &Path) -> io::Result<String> {
    match std::fs::symlink_metadata(file) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(String::new()),
        Err(e) => Err(e),
        Ok(m) if m.is_file() && m.len() <= 64 * 1024 => std::fs::read_to_string(file),
        Ok(_) => Err(io::Error::other(format!("{} isn't a plain file", file.display()))),
    }
}

/// The icon `dir` was given. Reads the disk: for a worker, or a single folder.
pub fn read(dir: &Path) -> Option<String> {
    text(&dir.join(FILE)).ok().and_then(|t| named(&t).map(str::to_string))
}

/// [`read`] for folders listed together in `parent`. Where folders are mounted as they're
/// touched, none is: looking into each would mount them all.
pub fn read_all(parent: Option<&gio::File>, dirs: &[PathBuf]) -> Vec<Option<String>> {
    let fs = parent.and_then(|p| p.query_filesystem_info("filesystem::type", gio::Cancellable::NONE).ok());
    if fs.and_then(|i| i.attribute_string("filesystem::type")).is_some_and(|t| t == "autofs") {
        return vec![None; dirs.len()];
    }
    dirs.iter().map(|d| read(d)).collect()
}

/// Gives `dir` the icon named, or its own again, and returns the one it had. The folder keeps
/// its modified time, so it stays where it is in a list ordered by it.
pub fn write(dir: &Path, icon: Option<&str>) -> io::Result<Option<String>> {
    use std::os::unix::fs::PermissionsExt;
    let file = dir.join(FILE);
    let old = text(&file)?;
    let was = named(&old).map(str::to_string);
    if was.as_deref() == icon {
        return Ok(was);
    }
    let before = std::fs::metadata(dir)?;
    let times = std::fs::FileTimes::new().set_accessed(before.accessed()?).set_modified(before.modified()?);
    match renamed(&old, icon) {
        Some(new) => {
            let mode = std::fs::metadata(&file).map_or(0o666, |m| m.permissions().mode() & 0o777);
            crate::atomic::write_mode(&file, new.as_bytes(), mode)?;
        }
        None => std::fs::remove_file(&file)?,
    }
    // Both times at once: only then are those watching the folder around it told.
    let _ = std::fs::File::open(dir).and_then(|d| d.set_times(times));
    Ok(was)
}

/// Tells other file managers that `files` look different now.
pub fn announce(files: &[gio::File]) {
    let uris: Vec<String> = files.iter().map(|f| f.uri().to_string()).collect();
    glib::spawn_future_local(async move {
        let Ok(conn) = gio::bus_get_future(gio::BusType::Session).await else { return };
        let _ = conn.emit_signal(None, "/", NOTIFY, "FilesChanged", Some(&(uris,).to_variant()));
    });
}

/// Runs `changed` with the files another program says look different now, for as long as this
/// one runs.
pub fn follow(changed: impl Fn(Vec<gio::File>) + 'static) {
    glib::spawn_future_local(async move {
        let Ok(conn) = gio::bus_get_future(gio::BusType::Session).await else { return };
        let watching = conn.subscribe_to_signal(None, Some(NOTIFY), Some("FilesChanged"), None, None, gio::DBusSignalFlags::NONE, move |sig| {
            if let Some((uris,)) = sig.parameters.get::<(Vec<String>,)>() {
                changed(uris.iter().map(|u| gio::File::for_uri(u)).collect());
            }
        });
        std::mem::forget(watching);
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_icon_is_read_only_from_its_own_group() {
        assert_eq!(named("[Desktop Entry]\nIcon=folder-red\n"), Some("folder-red"));
        assert_eq!(named("[Dolphin]\nIcon=no\n\n[Desktop Entry]\nName=x\nIcon = folder-red \n"), Some("folder-red"));
        assert_eq!(named("[Desktop Entry]\nIcon=\nIconSize=3\n[Other]\nIcon=no"), None);
        assert_eq!(named(""), None);
    }

    #[test]
    fn changing_the_icon_keeps_everything_else() {
        let kde = "[Desktop Entry]\nName[tr]=Şey\nIcon=folder-red\n\n[Dolphin]\nViewMode=1\n";
        assert_eq!(renamed(kde, Some("folder-blue")).unwrap(), "[Desktop Entry]\nIcon=folder-blue\nName[tr]=Şey\n\n[Dolphin]\nViewMode=1\n");
        let gone = renamed(kde, None).unwrap();
        assert!(named(&gone).is_none() && gone.contains("Name[tr]=Şey") && gone.contains("ViewMode=1"));
        assert_eq!(renamed("[Dolphin]\nViewMode=1\n", Some("folder-red")).unwrap(), "[Dolphin]\nViewMode=1\n\n[Desktop Entry]\nIcon=folder-red\n");
        assert_eq!(renamed("", Some("folder-red")).unwrap(), "[Desktop Entry]\nIcon=folder-red\n");
        assert_eq!(renamed("[Desktop Entry]\nIcon=folder-red\n", None), None);
    }

    #[test]
    fn a_folder_keeps_its_time_and_is_left_clean_afterwards() {
        let dir = std::env::temp_dir().join(format!("digit-foldericon-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let time = std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_000_000_000);
        std::fs::File::open(&dir).unwrap().set_modified(time).unwrap();
        let modified = || std::fs::metadata(&dir).unwrap().modified().unwrap();
        assert_eq!(write(&dir, None).unwrap(), None);
        assert_eq!(write(&dir, Some("folder-red")).unwrap(), None);
        assert_eq!((read(&dir).as_deref(), modified()), (Some("folder-red"), time));
        assert_eq!(write(&dir, None).unwrap().as_deref(), Some("folder-red"));
        assert_eq!((std::fs::read_dir(&dir).unwrap().count(), modified()), (0, time));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_link_in_its_place_is_neither_followed_nor_written_through() {
        let dir = std::env::temp_dir().join(format!("digit-foldericon-link-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("folder")).unwrap();
        let other = dir.join("other");
        std::fs::write(&other, "[Desktop Entry]\nIcon=folder-red\n").unwrap();
        std::os::unix::fs::symlink(&other, dir.join("folder").join(FILE)).unwrap();
        assert_eq!(read(&dir.join("folder")), None);
        assert!(write(&dir.join("folder"), Some("folder-blue")).is_err());
        assert_eq!(std::fs::read_to_string(&other).unwrap(), "[Desktop Entry]\nIcon=folder-red\n");
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
