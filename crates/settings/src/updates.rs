use crate::{flatpak, fw, pk, system, ui};
use gtk::{gio, glib, prelude::*};
use std::rc::Rc;

#[derive(Clone, Copy)]
enum Update {
    System(pk::Progress),
    Flatpak,
}

thread_local! {
    static ACTIVE: std::cell::Cell<Option<Update>> = const { std::cell::Cell::new(None) };
}

/// A new window gets a new activity bar, even when the transaction is still running.
pub fn show_progress() {
    match ACTIVE.get() {
        Some(Update::System(progress)) => ui::progress("Updating")(progress),
        Some(Update::Flatpak) => ui::busy("Updating Flatpak apps", None),
        None => {}
    }
}

fn start(update: Update, task: impl Future<Output = Result<(), String>> + 'static) {
    if !ui::begin() { return; }
    ACTIVE.set(Some(update));
    show_progress();
    crate::reload("updates");
    // Take the hold before yielding to GTK. Closing the last window can happen
    // before the first poll, and the notification also needs the main loop.
    let hold = gio::Application::default().map(|app| app.hold());
    glib::spawn_future_local(async move {
        let _hold = hold;
        let result = task.await;
        ACTIVE.set(None);
        ui::end();
        let (success, failure) = match update {
            Update::System(_) => ("Updates installed", "System update failed"),
            Update::Flatpak => ("Flatpak apps updated", "Flatpak update failed"),
        };
        if crate::main_window().is_some() {
            match result {
                Ok(()) => ui::done(success),
                Err(e) => ui::fail(&e),
            }
            crate::reload("updates");
        } else {
            let summary = match result {
                Ok(()) => success,
                Err(e) => {
                    eprintln!("digit-settings: {failure}: {e}");
                    failure
                }
            };
            notify(summary).await;
        }
    });
}

async fn notify(summary: &str) {
    let Ok(conn) = gio::bus_get_future(gio::BusType::Session).await else { return };
    let hints = glib::VariantDict::new(None);
    hints.insert("desktop-entry", crate::APP_ID);
    let args = ("Digit Settings", 0u32, crate::APP_ID, summary, "", Vec::<String>::new(), hints, -1i32).to_variant();
    let interface = "org.freedesktop.Notifications";
    if let Err(e) = conn.call_future(Some(interface), "/org/freedesktop/Notifications", interface, "Notify",
        Some(&args), None, gio::DBusCallFlags::NONE, 3000).await {
        eprintln!("digit-settings: could not send update notification: {e}");
    }
}

fn rolling() -> bool {
    let id = system::os_id();
    id.contains("tumbleweed") || id.contains("slowroll") || id.contains("microos")
}

pub fn build() -> gtk::Widget {
    let (scroll, body) = ui::page("Updates", "Nothing is installed without your confirmation. Packages must be signed by a trusted repository.");
    body.append(&ui::heading("System packages"));
    let sys = Rc::new(ui::card());
    body.append(&*sys);
    body.append(&ui::heading("Flatpak apps"));
    let apps = Rc::new(ui::card());
    body.append(&*apps);
    body.append(&ui::heading("Firmware"));
    let firm = Rc::new(ui::card());
    body.append(&*firm);
    sys.set_sensitive(ACTIVE.get().is_none());
    apps.set_sensitive(ACTIVE.get().is_none());
    if matches!(ACTIVE.get(), Some(Update::System(_))) {
        sys.append(&ui::row(Some("system_update_alt"), "Updating system packages…", "").0);
    } else {
        load_system(sys, false);
    }
    if matches!(ACTIVE.get(), Some(Update::Flatpak)) {
        apps.append(&ui::row(Some("package_2"), "Updating Flatpak apps…", "").0);
    } else {
        load_flatpak(apps);
    }
    load_firmware(firm.clone());
    scroll.upcast()
}

fn load_system(card: Rc<gtk::Box>, refresh: bool) {
    ui::clear(&card);
    let (row, _) = ui::row(Some("deployed_code"), if refresh { "Refreshing repositories…" } else { "Checking for updates…" }, "");
    card.append(&row);
    glib::spawn_future_local(async move {
        if refresh {
            if !ui::begin() {
                return;
            }
            let r = pk::refresh(ui::progress("Refreshing")).await;
            ui::end();
            match r {
                Ok(()) => ui::done("Repositories refreshed"),
                Err(e) => ui::fail(&e),
            }
        }
        let result = pk::updates().await;
        ui::clear(&card);
        let list = match result {
            Ok(l) => l,
            Err(e) => {
                card.append(&ui::packages_failed("Could not check for updates", &e));
                return;
            }
        };
        let security = list.iter().filter(|p| p.info == pk::INFO_SECURITY).count();
        let important = list.iter().filter(|p| matches!(p.info, pk::INFO_IMPORTANT | pk::INFO_CRITICAL)).count();
        let (title, sub) = if list.is_empty() {
            ("Your system is up to date".to_string(), String::new())
        } else {
            (format!("{} updates available", list.len()), [(security, "security"), (important, "important")].iter().filter(|(n, _)| *n > 0).map(|(n, l)| format!("{n} {l}")).collect::<Vec<_>>().join(" · "))
        };
        let (row, end) = ui::row(Some(if list.is_empty() { "check_circle" } else { "system_update_alt" }), &title, &sub);
        let check = ui::button("Check", "");
        end.append(&check);
        let c = card.clone();
        check.connect_clicked(move |_| load_system(c.clone(), true));
        if !list.is_empty() {
            let update = ui::button("Update", "accent");
            end.append(&update);
            let ids: Vec<String> = list.iter().map(|p| p.id.clone()).collect();
            update.connect_clicked(move |b| update_system(b, ids.clone()));
        }
        card.append(&row);
        if !list.is_empty() {
            let mut sorted = list.clone();
            sorted.sort_by_key(|p| (p.info != pk::INFO_SECURITY, p.name().to_lowercase()));
            let exp = gtk::Expander::new(Some("Show packages"));
            exp.set_margin_start(14);
            exp.set_margin_bottom(6);
            let pending = std::cell::RefCell::new(Some(sorted));
            exp.connect_expanded_notify(move |e| {
                if !e.is_expanded() {
                    return;
                }
                let Some(sorted) = pending.borrow_mut().take() else { return };
                let inner = ui::list();
                for p in sorted.iter().take(300) {
                    let (r, end) = ui::row(None, p.name(), &format!("{} · {}", p.version(), p.repo()));
                    if p.info == pk::INFO_SECURITY {
                        end.append(&ui::badge("Security", "warn"));
                    }
                    inner.append(&r);
                }
                e.set_child(Some(&inner));
            });
            card.append(&exp);
        }
    });
}

fn update_system(button: &gtk::Button, ids: Vec<String>) {
    let parent = ui::root(button);
    if rolling() {
        ui::confirm(
            parent,
            "Update with zypper dup",
            "Rolling releases are updated with a full distribution upgrade. It can ask about conflicts or vendor changes, so it opens in a terminal where you see every step and answer each question. Your password goes to sudo in the terminal, never to this app.",
            &[],
            "Open terminal",
            "accent",
            || {
                if let Err(e) = ui::terminal(&["sudo", "zypper", "dup"]) {
                    ui::fail(&format!("Could not open a terminal: {e}"));
                }
            },
        );
        return;
    }
    let ids: Vec<String> = ids.into_iter().filter(|i| crate::guard::package_id(i)).collect();
    glib::spawn_future_local(async move {
        if !ui::begin() {
            return;
        }
        let sim = pk::update(&ids, true, ui::progress("Checking")).await;
        ui::end();
        match sim {
            Ok(changes) => {
                ui::done("Ready to update");
                let items: Vec<String> = changes.iter().map(|p| format!("{} {}", p.name(), p.version())).collect();
                ui::confirm(parent, "Install updates?", &format!("{} packages will change.", changes.len()), &items, "Update", "accent", move || {
                    start(Update::System(pk::Progress::default()), async move {
                        pk::update(&ids, false, |progress| {
                            ACTIVE.set(Some(Update::System(progress)));
                            show_progress();
                        }).await.map(|_| ())
                    });
                });
            }
            Err(e) => ui::fail(&e),
        }
    });
}

fn load_flatpak(card: Rc<gtk::Box>) {
    ui::clear(&card);
    if !flatpak::available() {
        card.append(&ui::get("Flatpak isn't installed", "Apps from Flathub need it. Get it from Digit Store", "flatpak"));
        return;
    }
    card.append(&ui::row(Some("package_2"), "Checking Flatpak apps…", "").0);
    glib::spawn_future_local(async move {
        let result = flatpak::updates().await;
        let installed = flatpak::installed().await.unwrap_or_default();
        ui::clear(&card);
        match result {
            Ok(list) => {
                let title = if list.is_empty() { "All Flatpak apps are up to date".to_string() } else { format!("{} app updates", list.len()) };
                let (row, end) = ui::row(Some("package_2"), &title, if list.is_empty() { "" } else { "Updated from Flathub without touching the system" });
                if !list.is_empty() {
                    let b = ui::button("Update apps", "accent");
                    end.append(&b);
                    b.connect_clicked(|_| start(Update::Flatpak, flatpak::update_all()));
                }
                card.append(&row);
                for (id, version) in &list {
                    let app = installed.iter().find(|a| a.id == *id);
                    let desktop = gio_unix::DesktopAppInfo::new(&format!("{id}.desktop"));
                    let name = app.map(|a| a.name.clone()).filter(|n| !n.is_empty()).or_else(|| desktop.as_ref().map(|d| d.display_name().to_string())).unwrap_or_else(|| id.rsplit('.').next().unwrap_or(id).to_string());
                    let from = app.map(|a| a.version.clone()).unwrap_or_default();
                    let sub = match (from.is_empty(), version.is_empty()) {
                        (false, false) if from != *version => format!("{from} → {version}"),
                        (_, false) => version.clone(),
                        _ => "New build available".to_string(),
                    };
                    let (r, _) = ui::row(None, &name, &sub);
                    let image = match desktop.as_ref().and_then(kit::terminal::icon) {
                        Some(i) => gtk::Image::from_gicon(&i),
                        None => gtk::Image::from_icon_name("application-x-executable"),
                    };
                    image.set_pixel_size(28);
                    r.prepend(&image);
                    card.append(&r);
                }
            }
            Err(e) => card.append(&ui::row(Some("error"), "Could not check Flatpak apps", &e).0),
        }
    });
}

fn load_firmware(card: Rc<gtk::Box>) {
    ui::clear(&card);
    card.append(&ui::row(Some("memory"), "Reading devices…", "").0);
    glib::spawn_future_local(async move {
        let result = fw::devices().await;
        ui::clear(&card);
        match result {
            Ok(devices) => {
                let updatable = devices.iter().filter(|d| d.updatable).count();
                let (row, end) = ui::row(Some("memory"), &format!("{} devices", devices.len()), &format!("{updatable} support firmware updates through fwupd"));
                let b = ui::button("Check firmware", "");
                end.append(&b);
                b.connect_clicked(|_| {
                    if let Err(e) = ui::terminal(&["fwupdmgr", "update"]) {
                        ui::fail(&e);
                    }
                });
                card.append(&row);
                for d in devices.iter().take(12) {
                    let (r, end) = ui::row(None, &d.name, &format!("{} · {}", d.vendor, d.version));
                    if d.updatable {
                        end.append(&ui::badge("Updatable", ""));
                    }
                    card.append(&r);
                }
            }
            Err(e) if e == fw::MISSING => card.append(&ui::get(&e, "Firmware updates need it. Get it from Digit Store", "fwupd")),
            Err(e) => card.append(&ui::row(Some("error"), "Firmware service unavailable", &e).0),
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windowless_update_waits_for_result_and_notifies_once() {
        // Own the notifications name only in an isolated child bus.
        let Ok(case) = std::env::var("DIGIT_UPDATE_TEST") else {
            for case in ["success", "failure"] {
                let out = std::process::Command::new("dbus-run-session")
                    .arg("--").arg(std::env::current_exe().unwrap())
                    .args(["--exact", "updates::tests::windowless_update_waits_for_result_and_notifies_once", "--nocapture"])
                    .env("DIGIT_UPDATE_TEST", case).output().unwrap();
                assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
            }
            return;
        };
        let conn = gio::bus_get_sync(gio::BusType::Session, gio::Cancellable::NONE).unwrap();
        let name = "org.freedesktop.Notifications";
        conn.call_sync(Some("org.freedesktop.DBus"), "/org/freedesktop/DBus", "org.freedesktop.DBus",
            "RequestName", Some(&(name, 0u32).to_variant()), None, gio::DBusCallFlags::NONE, 2000, gio::Cancellable::NONE).unwrap();
        let node = gio::DBusNodeInfo::for_xml(r#"<node><interface name="org.freedesktop.Notifications">
            <method name="Notify"><arg type="s"/><arg type="u"/><arg type="s"/><arg type="s"/>
            <arg type="s"/><arg type="as"/><arg type="a{sv}"/><arg type="i"/><arg type="u" direction="out"/>
            </method></interface></node>"#).unwrap();
        let messages = Rc::new(std::cell::RefCell::new(Vec::new()));
        let received = messages.clone();
        let _id = conn.register_object("/org/freedesktop/Notifications", &node.lookup_interface(name).unwrap())
            .method_call(move |_, _, _, _, _, params, invocation| {
                received.borrow_mut().push(params.child_value(3).get::<String>().unwrap());
                invocation.return_value(Some(&(1u32,).to_variant()));
            }).build().unwrap();

        let app = gio::Application::new(None, gio::ApplicationFlags::NON_UNIQUE);
        let success = case == "success";
        app.connect_activate(move |_| {
            let update = if success { Update::System(pk::Progress::default()) } else { Update::Flatpak };
            start(update, async move {
                glib::timeout_future(std::time::Duration::from_millis(10)).await;
                if success { Ok(()) } else { Err("private backend details".into()) }
            });
        });
        assert_eq!(app.run_with_args(&["test"]), glib::ExitCode::SUCCESS);
        assert!(ACTIVE.get().is_none());
        assert_eq!(messages.borrow().as_slice(), [if success { "Updates installed" } else { "Flatpak update failed" }]);
    }
}
