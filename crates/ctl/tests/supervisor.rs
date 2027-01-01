//! Use the real controller with a disposable shell and no display connection.
use std::fs;
use std::os::unix::{fs::PermissionsExt, net::UnixListener};
use std::path::PathBuf;
use std::process::{Child, Command, ExitStatus};
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant};

/// Held while a program is written and while one is started. The tests run at once, and a child
/// another one starts has the files open here until it is its own program: a program that is
/// still open for writing there can't be run ("Text file busy").
static PROGRAMS: Mutex<()> = Mutex::new(());

fn programs() -> MutexGuard<'static, ()> {
    PROGRAMS.lock().unwrap_or_else(|e| e.into_inner())
}

struct Session(PathBuf);

impl Session {
    fn new(name: &str) -> Self {
        let root = std::env::temp_dir().join(format!("digit-watch-{}-{name}", std::process::id()));
        fs::create_dir(&root).unwrap();
        fs::create_dir(root.join("bin")).unwrap();
        {
            let _alone = programs();
            fs::copy(env!("CARGO_BIN_EXE_digitctl"), root.join("bin/digitctl")).unwrap();
        }
        drop(UnixListener::bind(root.join("display")).unwrap());
        Self(root)
    }

    fn launch(&self, script: &str) -> Child {
        let shell = self.0.join("bin/digit");
        let _alone = programs();
        fs::write(&shell, format!("#!/bin/sh\nset -e\ntest \"$1\" = --supervised\n{script}\n")).unwrap();
        fs::set_permissions(shell, fs::Permissions::from_mode(0o700)).unwrap();
        self.command().spawn().unwrap()
    }

    fn launch_again(&self) -> Child {
        let _alone = programs();
        self.command().spawn().unwrap()
    }

    fn command(&self) -> Command {
        let mut cmd = Command::new(self.0.join("bin/digitctl"));
        cmd.arg("supervise").env("XDG_RUNTIME_DIR", &self.0).env("XDG_CACHE_HOME", &self.0)
            .env("WAYLAND_DISPLAY", "display").current_dir(&self.0);
        cmd
    }

    fn report(&self) -> serde_json::Value {
        serde_json::from_slice(&fs::read(self.0.join("digit/last-shell-crash.json")).unwrap()).unwrap()
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn wait(mut child: Child) -> ExitStatus {
    let deadline = Instant::now() + Duration::from_secs(10);
    while Instant::now() < deadline {
        if let Some(status) = child.try_wait().unwrap() { return status; }
        std::thread::sleep(Duration::from_millis(20));
    }
    let _ = child.kill();
    let _ = child.wait();
    panic!("supervisor did not finish");
}

#[test]
fn restarts_only_after_crashes_or_an_explicit_restart() {
    let session = Session::new("restart");
    assert!(wait(session.launch("kill -TERM $$")).success());
    assert!(wait(session.launch("if [ ! -e again ]; then touch again; exit 75; fi; touch ready")).success());
    assert!(session.0.join("ready").exists());
    assert!(!session.0.join("digit/last-shell-crash.json").exists());
    assert!(wait(session.launch("if [ ! -e once ]; then touch once; kill -KILL $$; fi; touch recovered")).success());
    assert_eq!(session.report()["signal"], libc::SIGKILL);
    assert!(session.0.join("recovered").exists());
    assert!(wait(session.launch("rm display; exit 1")).success());
}

#[test]
fn stops_after_three_failures() {
    let session = Session::new("limit");
    assert!(!wait(session.launch("echo attempt >> attempts; exit 101")).success());
    assert_eq!(fs::read_to_string(session.0.join("attempts")).unwrap().lines().count(), 3);
    assert_eq!(session.report()["limit_reached"], true);
    assert_eq!(session.report()["exit_code"], 101);
}

#[test]
fn refuses_duplicates_and_forwards_shutdown_to_the_child() {
    let session = Session::new("shutdown");
    let child = session.launch("trap 'touch stopped; exit 0' TERM; touch ready; while true; do sleep 0.05; done");
    for _ in 0..200 {
        if session.0.join("ready").exists() { break; }
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(session.0.join("ready").exists());
    assert!(!wait(session.launch_again()).success());
    // SAFETY: the unreaped child belongs to this test.
    assert_eq!(unsafe { libc::kill(child.id() as _, libc::SIGTERM) }, 0);
    assert!(wait(child).success());
    assert!(session.0.join("stopped").exists());
}
