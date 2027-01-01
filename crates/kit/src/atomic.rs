//! Writing a file whole or not at all: the bytes go to a new file beside it, which is synced and
//! then renamed over it, so a crash or a full disk leaves the old file or the new one, never
//! part of either. Every state and settings file Digit keeps is written this way.

use std::collections::HashMap;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

/// Replaces `path` with `bytes`, making its folder when it is missing.
pub fn write(path: &Path, bytes: impl AsRef<[u8]>) -> io::Result<()> {
    write_mode(path, bytes.as_ref(), 0o666)
}

pub(crate) fn write_mode(path: &Path, bytes: &[u8], mode: u32) -> io::Result<()> {
    use std::os::unix::fs::OpenOptionsExt;
    let parent = path.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(Path::new("."));
    std::fs::create_dir_all(parent)?;
    let name = path.file_name().ok_or_else(|| io::Error::other("no file name"))?.to_string_lossy();
    static NEXT: AtomicU64 = AtomicU64::new(0);
    // A name nobody else is writing to, even another Digit program saving the same file.
    let (tmp, mut file) = loop {
        let tmp = parent.join(format!(".{name}.{}.{}.new", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)));
        match std::fs::OpenOptions::new().write(true).create_new(true).mode(mode).open(&tmp) {
            Ok(file) => break (tmp, file),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    };
    let result = file.write_all(bytes).and_then(|()| file.sync_all()).and_then(|()| std::fs::rename(&tmp, path));
    if result.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    result
}

/// Removes the temporary files in `dir` of programs that ended while they wrote them.
pub fn tidy(dir: &Path) {
    for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let name = entry.file_name();
        let Some(writer) = name.to_str().and_then(writer_of) else { continue };
        if !Path::new("/proc").join(writer.to_string()).exists() && entry.file_type().is_ok_and(|t| t.is_file()) {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}

/// The process whose temporary file `name` is, as [`write_mode`] names them.
fn writer_of(name: &str) -> Option<u32> {
    let mut parts = name.strip_prefix('.')?.strip_suffix(".new")?.rsplitn(3, '.');
    parts.next()?.parse::<u64>().ok()?;
    let writer = parts.next()?.parse().ok()?;
    parts.next().filter(|n| !n.is_empty()).map(|_| writer)
}

/// Each path written in order (see [`write_behind`]): the newest write that reached it.
static WRITTEN: Mutex<Option<HashMap<PathBuf, Arc<Mutex<u64>>>>> = Mutex::new(None);
static ASKED: AtomicU64 = AtomicU64::new(1);
/// Writes from [`write_behind`] still on their way.
static ON_THE_WAY: AtomicU64 = AtomicU64::new(0);

/// Writes `bytes` to `path` as write number `seq`, unless a newer one got there first.
fn write_in_order(path: &Path, bytes: &[u8], seq: u64) -> io::Result<()> {
    let slot = {
        let mut all = WRITTEN.lock().unwrap_or_else(|e| e.into_inner());
        all.get_or_insert_with(HashMap::new).entry(path.to_path_buf()).or_default().clone()
    };
    let mut last = slot.lock().unwrap_or_else(|e| e.into_inner());
    if *last > seq {
        return Ok(());
    }
    write(path, bytes)?;
    *last = seq;
    Ok(())
}

/// [`write`] on a worker thread, so a slow disk never holds up the caller's frames; `done` is
/// told how it went, back on the main loop. Writes to one path land in the order they were
/// asked for: one that would land after a newer one is dropped.
pub fn write_behind(path: PathBuf, bytes: Vec<u8>, done: impl FnOnce(io::Result<()>) + 'static) {
    let seq = ASKED.fetch_add(1, Ordering::Relaxed);
    ON_THE_WAY.fetch_add(1, Ordering::AcqRel);
    // Handed to the worker now, not once the main loop next runs: a write asked for just as
    // the program quits still lands, and [`finish_behind`] waits for it.
    let writing = gtk::gio::spawn_blocking(move || {
        let r = write_in_order(&path, &bytes, seq);
        ON_THE_WAY.fetch_sub(1, Ordering::AcqRel);
        r
    });
    gtk::glib::spawn_future_local(async move {
        done(writing.await.unwrap_or_else(|_| Err(io::Error::other("the writer stopped"))));
    });
}

/// Waits up to `limit` for what [`write_behind`] still has on its way, so a program quitting
/// doesn't cut a write off and leave its temporary file behind. Whether all of them landed.
pub fn finish_behind(limit: std::time::Duration) -> bool {
    let end = std::time::Instant::now() + limit;
    while ON_THE_WAY.load(Ordering::Acquire) > 0 {
        if std::time::Instant::now() >= end {
            return false;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    true
}

/// [`write`] now, in order with [`write_behind`]: what's still on its way to `path` and older
/// doesn't land over it. For writing as a program quits.
pub fn write_now(path: &Path, bytes: &[u8]) -> io::Result<()> {
    write_in_order(path, bytes, ASKED.fetch_add(1, Ordering::Relaxed))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn a_write_behind_lands_without_the_main_loop_running() {
        let dir = std::env::temp_dir().join(format!("digit-atomic-behind-{}", std::process::id()));
        let file = dir.join("history");
        let ctx = gtk::glib::MainContext::new();
        ctx.with_thread_default(|| write_behind(file.clone(), b"kept".to_vec(), |_| {})).unwrap();
        // Nobody runs `ctx`, as when a program quits: the write still lands.
        assert!(finish_behind(std::time::Duration::from_secs(5)));
        assert_eq!(std::fs::read(&file).unwrap(), b"kept");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn only_files_left_half_written_are_tidied_away() {
        let dir = std::env::temp_dir().join(format!("digit-atomic-tidy-{}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        // More than a process id can be: nobody's.
        let left = ".history.bin.4294967295.12.new";
        let mine = format!(".history.bin.{}.1.new", std::process::id());
        let keep = ["history.bin", ".history.new", ".a.b.new", "history.bin.4294967295.12.new", ".history.bin.4294967295.x.new", &mine];
        for name in keep.iter().copied().chain([left]) { std::fs::write(dir.join(name), "x").unwrap(); }
        tidy(&dir);
        assert!(!dir.join(left).exists());
        assert!(keep.iter().all(|n| dir.join(n).exists()));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn an_older_write_never_lands_over_a_newer_one() {
        let dir = std::env::temp_dir().join(format!("digit-atomic-order-{}", std::process::id()));
        let file = dir.join("history");
        let (first, second) = (ASKED.fetch_add(1, Ordering::Relaxed), ASKED.fetch_add(1, Ordering::Relaxed));
        // The second lands first; the first, coming after it, is dropped.
        write_in_order(&file, b"second", second).unwrap();
        write_in_order(&file, b"first", first).unwrap();
        assert_eq!(std::fs::read(&file).unwrap(), b"second");
        write_now(&file, b"last").unwrap();
        assert_eq!(std::fs::read(&file).unwrap(), b"last");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_write_replaces_the_file_whole_and_a_failed_one_keeps_the_old() {
        let dir = std::env::temp_dir().join(format!("digit-atomic-{}", std::process::id()));
        let file = dir.join("nested/state.json");
        write(&file, "original").unwrap();
        write(&file, "replacement").unwrap();
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "replacement");
        // A folder it can't write to: the old file stays, and no temporary file is left.
        let folder = file.parent().unwrap();
        std::fs::set_permissions(folder, std::fs::Permissions::from_mode(0o555)).unwrap();
        let failed = write(&file, "lost");
        std::fs::set_permissions(folder, std::fs::Permissions::from_mode(0o755)).unwrap();
        if failed.is_ok() {
            // Running as root: permissions don't stop anything, so there is nothing to check.
            std::fs::remove_dir_all(&dir).unwrap();
            return;
        }
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "replacement");
        assert_eq!(std::fs::read_dir(folder).unwrap().count(), 1);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
