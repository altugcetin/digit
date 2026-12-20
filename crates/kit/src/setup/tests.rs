use super::*;
use std::path::Path;
use std::process::Command;

// GLib caches XDG paths. Each case runs in its own process, with the environment set
// before any GLib calls; other tests can run in parallel without environment mutation.
fn isolated(name: &str, session: Option<&str>, check: impl FnOnce(&Path)) {
    if std::env::var("DIGIT_SESSION_TEST").as_deref() == Ok(name) {
        check(&gtk::glib::user_config_dir());
        return;
    }
    let root = std::env::temp_dir().join(format!("digit-session-{}-{name}", std::process::id()));
    std::fs::create_dir_all(&root).unwrap();
    let mut cmd = Command::new(std::env::current_exe().unwrap());
    cmd.args(["--exact", &format!("setup::tests::{name}"), "--nocapture"])
        .env("DIGIT_SESSION_TEST", name)
        .env("XDG_CONFIG_HOME", &root)
        .env("XDG_CACHE_HOME", root.join("cache"))
        .env("GSETTINGS_BACKEND", "memory")
        .env_remove("DBUS_SESSION_BUS_ADDRESS")
        .env("NIRI_SOCKET", root.join("unused-socket"))
        .env_remove("HYPRLAND_INSTANCE_SIGNATURE")
        .env_remove("DIGIT_SESSION")
        .env_remove("DISPLAY")
        .env_remove("WAYLAND_DISPLAY");
    if let Some(session) = session {
        cmd.env("DIGIT_SESSION", session);
    }
    let out = cmd.output().unwrap();
    std::fs::remove_dir_all(&root).unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stdout).to_string() + &String::from_utf8_lossy(&out.stderr)
    );
}

#[test]
fn prepare_creates_session_files_and_preserves_user_changes() {
    isolated(
        "prepare_creates_session_files_and_preserves_user_changes",
        None,
        |root| {
            for (wm, main, user, ext) in [
                ("hyprland", "hyprland.lua", "user.lua", "lua"),
                ("niri", "config.kdl", "user.kdl", "kdl"),
            ] {
                prepare(wm).unwrap();
                let dir = root.join("digit").join(wm);
                assert!(dir.join(main).is_file());
                assert!(dir.join("digit").join(format!("init.{ext}")).is_file());
                assert!(
                    dir.join("digit")
                        .join(format!("digit-keybinds.{ext}"))
                        .is_file()
                );
                assert!(
                    std::fs::read_to_string(dir.join(user))
                        .unwrap()
                        .contains("load last")
                );
                std::fs::write(dir.join(user), "personal additions\n").unwrap();
                std::fs::write(dir.join(main), "old entry").unwrap();
                prepare(wm).unwrap();
                assert_eq!(
                    std::fs::read_to_string(dir.join(user)).unwrap(),
                    "personal additions\n"
                );
                assert_ne!(
                    std::fs::read_to_string(dir.join(main)).unwrap(),
                    "old entry"
                );
            }
            assert!(!root.join("hypr").exists());
            assert!(!root.join("niri").exists());
        },
    );
}

#[test]
fn apply_outside_digit_session_writes_nothing() {
    isolated("apply_outside_digit_session_writes_nothing", None, |root| {
        assert!(!installed());
        assert!(!hyprconf::installed());
        assert!(!niriconf::installed());
        apply().unwrap();
        hyprconf::apply().unwrap();
        assert!(!sync_all().unwrap());
        assert_eq!(std::fs::read_dir(root).unwrap().count(), 0);
    });
}

#[test]
fn sync_only_writes_the_active_digit_session() {
    isolated(
        "sync_only_writes_the_active_digit_session",
        Some("niri"),
        |root| {
            assert!(installed());
            assert!(!hyprconf::installed());
            assert!(niriconf::installed());
            apply().unwrap();
            assert!(root.join("digit/niri/config.kdl").is_file());
            assert!(!root.join("digit/hyprland").exists());
            let user = root.join("digit/niri/user.kdl");
            std::fs::write(&user, "// my settings").unwrap();
            assert!(!sync_all().unwrap());
            assert_eq!(std::fs::read_to_string(user).unwrap(), "// my settings");
        },
    );
}

#[test]
fn nvidia_variables_require_opt_in_and_can_be_removed() {
    isolated(
        "nvidia_variables_require_opt_in_and_can_be_removed",
        None,
        |root| {
            assert!(!crate::prefs::path().exists());
            // Missing preferences default off; regenerate the same files when toggled.
            for enabled in [None, Some(true), Some(false)] {
                if let Some(enabled) = enabled {
                    crate::prefs::set("nvidia_env", toml::Value::Boolean(enabled)).unwrap();
                }
                for (wm, ext) in [("hyprland", "lua"), ("niri", "kdl")] {
                    // Preparing again, as a later install does, preserves the opt-in.
                    for _ in 0..2 {
                        prepare(wm).unwrap();
                        let path = root.join(format!("digit/{wm}/digit/digit-base.{ext}"));
                        let base = std::fs::read_to_string(path).unwrap();
                        for (key, value) in [
                            ("LIBVA_DRIVER_NAME", "nvidia"),
                            ("__GLX_VENDOR_LIBRARY_NAME", "nvidia"),
                            ("NVD_BACKEND", "direct"),
                        ] {
                            let line = if wm == "hyprland" {
                                format!("hl.env(\"{key}\", \"{value}\")")
                            } else {
                                format!("    {key} \"{value}\"")
                            };
                            assert_eq!(
                                base.lines().filter(|l| *l == line).count(),
                                usize::from(enabled.unwrap_or(false)),
                                "{wm}: {key}, preference {enabled:?}"
                            );
                            assert_eq!(base.contains(key), enabled.unwrap_or(false));
                        }
                    }
                }
            }
        },
    );
}

#[test]
fn prepare_reports_write_failures() {
    isolated("prepare_reports_write_failures", None, |root| {
        std::fs::write(root.join("digit"), "not a directory").unwrap();
        assert!(prepare("hyprland").is_err());
        assert!(prepare("niri").is_err());
        assert!(prepare("unsupported").is_err());
    });
}

#[test]
fn cursor_configs_validate_with_selected_and_default_theme() {
    isolated("cursor_configs_validate_with_selected_and_default_theme", None, |root| {
        for theme in ["Breeze", ""] {
            crate::prefs::set("cursor_theme", toml::Value::String(theme.into())).unwrap();
            crate::prefs::set("cursor_size", toml::Value::Integer(32)).unwrap();
            for wm in ["hyprland", "niri"] {
                prepare(wm).unwrap();
                let mut cmd = if wm == "niri" {
                    let mut cmd = Command::new("niri");
                    cmd.args(["validate", "-c"]).arg(root.join("digit/niri/config.kdl"));
                    cmd
                } else {
                    let mut cmd = Command::new("Hyprland");
                    cmd.args(["--verify-config", "-c"]).arg(root.join("digit/hyprland/hyprland.lua"));
                    cmd
                };
                cmd.env("XDG_RUNTIME_DIR", root).env_remove("NIRI_SOCKET");
                let out = match cmd.output() {
                    Ok(out) => out,
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => { eprintln!("{wm} validator unavailable; skipped"); continue; }
                    Err(e) => panic!("{wm}: {e}"),
                };
                assert!(out.status.success(), "{wm}, cursor {theme:?}: {}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
            }
        }
    });
}

#[test]
fn niri_says_super_alone_does_nothing_and_whether_other_keys_still_work() {
    let keys = |k: &[&str]| k.iter().map(|s| s.to_string()).collect::<Vec<_>>();
    assert!(can_bind_on(false, "SUPER"));
    assert!(!can_bind_on(true, "SUPER"));
    assert!(can_bind_on(true, "SUPER + K"));
    assert_eq!(unbindable_on(false, &keys(&["SUPER"])), None);
    assert_eq!(unbindable_on(true, &keys(&["SUPER + K"])), None);
    assert_eq!(unbindable_on(true, &keys(&["SUPER"])), Some("niri can't use Super alone yet; give it other keys"));
    assert_eq!(unbindable_on(true, &keys(&["SUPER", "SUPER + K"])), Some("niri can't use Super alone yet; its other keys still work"));
    assert_eq!(unbindable_on(true, &[]), None);
}
