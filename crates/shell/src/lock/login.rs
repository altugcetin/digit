//! Lock at login: the shell's first start in a session locks before anything is drawn.
use super::*;
use std::fs::OpenOptions;
use std::io;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

/// How often the lock is asked for, and how long each time.
const TRIES: usize = 3;
const WAIT: Duration = Duration::from_secs(4);

/// Locks at once when chosen and waits for the compositor to confirm it. Without a lock only a
/// session a password opened goes on; any other one ends. `None` when there was nothing to lock,
/// `Some(false)` when the desktop opens unlocked.
pub fn at_login(app: &Rc<App>) -> Option<bool> {
    let mark = process::display().map(|d| glib::user_runtime_dir().join(format!("digit-login-{d}")));
    if mark.as_deref().is_some_and(seen) { return None; }
    if !app.prefs.borrow().lock_at_login {
        // Turned on later, it waits for the next login.
        note(mark);
        return None;
    }
    let locked = glib::MainContext::default().block_on(async {
        for _ in 0..TRIES {
            if ensure(app, WAIT).await { return true; }
            glib::timeout_future(Duration::from_millis(500)).await;
        }
        let service = service().await;
        // It may have come late.
        if confirmed() { return true; }
        eprintln!("digit: no lock at login; the session was opened by {}", service.as_deref().unwrap_or("an unknown service"));
        if !service.as_deref().is_some_and(asked) { leave(service.as_deref()).await; }
        confirmed()
    });
    // Only now: a shell that crashed before this locks as it starts again.
    note(mark);
    Some(locked)
}

/// Whether the shell has started on this display before, past locking it.
fn seen(mark: &Path) -> bool {
    std::fs::symlink_metadata(mark).is_ok()
}

/// Later starts on this display, after a crash or an update, don't lock.
fn note(mark: Option<PathBuf>) {
    let Some(mark) = mark else { return };
    if let Err(e) = write(&mark) { eprintln!("digit: could not note the login: {e}"); }
}

fn write(mark: &Path) -> io::Result<()> {
    OpenOptions::new().create_new(true).write(true).mode(0o600).custom_flags(libc::O_NOFOLLOW).open(mark).map(drop)
}

/// The PAM service that opened this session.
async fn service() -> Option<String> {
    glib::future_with_timeout(Duration::from_secs(2), async { logind().await?.get_property::<String>("Service").await.ok() }).await.ok()?
}

/// Whether `service` always asks who logs in. greetd and a console login use one name with and
/// without a password, so they don't count.
fn asked(service: &str) -> bool {
    matches!(service, "sddm" | "lightdm" | "gdm-password" | "gdm-fingerprint" | "gdm-smartcard")
}

/// What can end the session.
#[derive(Clone, Copy, Debug, PartialEq)]
enum End {
    Compositor,
    Logind,
}

/// Which one is asked first. A compositor started from a console login would leave its shell
/// open behind it, so there the whole session goes at once.
fn ends(service: Option<&str>) -> [End; 2] {
    match service {
        Some("login") | None => [End::Logind, End::Compositor],
        _ => [End::Compositor, End::Logind],
    }
}

/// Ends the session, which takes this shell along.
async fn leave(service: Option<&str>) {
    for end in ends(service) {
        let _ = glib::future_with_timeout(Duration::from_secs(3), async {
            match end {
                End::Compositor => { let _ = gio::spawn_blocking(kit::wm::quit).await; }
                End::Logind => if let Some(s) = logind().await { let _ = s.call_method("Terminate", &()).await; }
            }
        }).await;
        glib::timeout_future(Duration::from_secs(5)).await;
    }
    eprintln!("digit: could not end the session");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_display_is_only_seen_once_it_is_noted() {
        let dir = std::env::temp_dir().join(format!("digit-login-{}", glib::uuid_string_random()));
        std::fs::create_dir(&dir).unwrap();
        let mark = dir.join("digit-login-7");
        assert!(!seen(&mark));
        write(&mark).unwrap();
        assert!(seen(&mark));
        // Another session has a display of its own.
        assert!(!seen(&dir.join("digit-login-8")));
        std::fs::remove_dir_all(&dir).unwrap();
        // A mark that can't be written never passes for a session that was locked.
        assert!(write(&mark).is_err() && !seen(&mark));
    }

    #[test]
    fn only_a_login_known_to_ask_goes_on_without_the_lock() {
        for s in ["sddm", "lightdm", "gdm-password"] { assert!(asked(s), "{s}"); }
        for s in ["sddm-autologin", "lightdm-autologin", "gdm-autologin", "greetd", "login", "systemd-user", ""] { assert!(!asked(s), "{s}"); }
    }

    #[test]
    fn a_console_session_ends_whole_before_its_shell_shows() {
        for s in [Some("login"), None] { assert_eq!(ends(s)[0], End::Logind, "{s:?}"); }
        for s in ["sddm-autologin", "gdm-autologin", "greetd"] { assert_eq!(ends(Some(s))[0], End::Compositor, "{s}"); }
    }
}
