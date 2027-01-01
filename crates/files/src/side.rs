mod devices;
mod phones;
mod place;
mod ring;

use gtk::{gdk, gio, glib, pango, prelude::*};
use std::cell::{Cell, RefCell};
use std::collections::HashSet;
use std::path::PathBuf;
use std::rc::Rc;

#[derive(Clone)]
enum Target {
    File(gio::File),
    Mount(gio::Mount),
    Volume(gio::Volume),
    Connect,
    /// A device KDE Connect reaches, by its id and name.
    Phone(String, String),
    /// A phone plugged in that GVfs can't read yet: the packages that teach it.
    Install(&'static [&'static str]),
}

/// What a row's eject button takes out: a mount, or a KDE Connect device's files.
enum Eject {
    Mount(gio::Mount),
    Phone(String),
}

pub struct Side {
    pub root: gtk::ScrolledWindow,
    list: gtk::ListBox,
    targets: RefCell<Vec<Option<Target>>>,
    monitor: gio::VolumeMonitor,
    mount_monitor: gio_unix::MountMonitor,
    device_start: Cell<usize>,
    device_count: Cell<usize>,
    refresh_pending: Cell<bool>,
    mounting: Rc<RefCell<HashSet<gio::Volume>>>,
    marking: Cell<bool>,
    /// The devices KDE Connect reaches, as last asked, and those being opened.
    phones: RefCell<Vec<phones::Kde>>,
    opening: Rc<RefCell<HashSet<String>>>,
    /// The USB buses, watched for a phone plugged in that needs GVfs taught first.
    usb: RefCell<Vec<gio::FileMonitor>>,
}

fn bookmarks_file() -> PathBuf {
    glib::user_config_dir().join("gtk-3.0/bookmarks")
}

pub fn bookmarks() -> Vec<(gio::File, String)> {
    std::fs::read_to_string(bookmarks_file())
        .unwrap_or_default()
        .lines()
        .filter_map(|l| {
            let mut parts = l.splitn(2, ' ');
            let uri = parts.next()?.trim();
            if uri.is_empty() {
                return None;
            }
            let f = gio::File::for_uri(uri);
            let label = parts.next().map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).unwrap_or_else(|| f.basename().map(|b| b.to_string_lossy().into_owned()).unwrap_or_else(|| uri.to_string()));
            Some((f, label))
        })
        .collect()
}

pub fn toggle_bookmark(file: &gio::File) {
    let mut list = bookmarks();
    let had = list.iter().any(|(f, _)| f.equal(file));
    if had {
        list.retain(|(f, _)| !f.equal(file));
    } else {
        let label = file.basename().map(|b| b.to_string_lossy().into_owned()).unwrap_or_default();
        list.push((file.clone(), label));
    }
    let body: String = list.iter().map(|(f, l)| format!("{} {l}\n", f.uri())).collect();
    let path = bookmarks_file();
    if let Some(d) = path.parent() {
        let _ = std::fs::create_dir_all(d);
    }
    if kit::atomic::write(&path, body).is_ok() {
        crate::toast(if had { "Removed from the sidebar" } else { "Added to the sidebar" });
        crate::rebuild_side();
    }
}

fn special(d: glib::UserDirectory) -> Option<gio::File> {
    glib::user_special_dir(d).filter(|p| *p != glib::home_dir() && p.is_dir()).map(gio::File::for_path)
}

impl Side {
    pub fn new() -> Rc<Side> {
        let list = gtk::ListBox::new();
        list.set_selection_mode(gtk::SelectionMode::Single);
        list.add_css_class("places");
        let root = gtk::ScrolledWindow::new();
        root.set_hscrollbar_policy(gtk::PolicyType::Never);
        root.set_vexpand(true);
        root.set_child(Some(&list));
        let side = Rc::new(Side {
            root, list, targets: RefCell::new(Vec::new()), monitor: gio::VolumeMonitor::get(), mount_monitor: gio_unix::MountMonitor::get(),
            device_start: Cell::new(0), device_count: Cell::new(0), refresh_pending: Cell::new(false), mounting: Rc::new(RefCell::new(HashSet::new())), marking: Cell::new(false),
            phones: RefCell::new(Vec::new()), opening: Rc::default(), usb: RefCell::new(Vec::new()),
        });
        let me = Rc::downgrade(&side);
        side.list.connect_row_activated(move |_, row| {
            if let Some(s) = me.upgrade() {
                s.activate(row.index() as usize);
            }
        });
        let me = Rc::downgrade(&side);
        side.list.connect_row_selected(move |_, row| {
            let Some(s) = me.upgrade() else { return };
            if s.marking.get() {
                return;
            }
            if let Some(r) = row {
                s.activate(r.index() as usize);
            }
        });
        for sig in ["mount-added", "mount-removed", "mount-changed", "volume-added", "volume-removed", "volume-changed", "drive-connected", "drive-disconnected", "drive-changed"] {
            let me = Rc::downgrade(&side);
            side.monitor.connect_local(sig, false, move |_| {
                if let Some(s) = me.upgrade() {
                    s.queue_devices();
                }
                None
            });
        }
        for sig in ["mounts-changed", "mountpoints-changed"] {
            let me = Rc::downgrade(&side);
            side.mount_monitor.connect_local(sig, false, move |_| {
                if let Some(s) = me.upgrade() {
                    s.queue_devices();
                }
                None
            });
        }
        let me = Rc::downgrade(&side);
        phones::watch(move || {
            if let Some(s) = me.upgrade() {
                s.load_phones();
            }
        });
        side.load_phones();
        for bus in phones::usb_buses() {
            let Ok(m) = gio::File::for_path(bus).monitor_directory(gio::FileMonitorFlags::NONE, None::<&gio::Cancellable>) else { continue };
            let me = Rc::downgrade(&side);
            m.connect_changed(move |_, _, _, _| {
                if let Some(s) = me.upgrade() {
                    s.queue_devices();
                }
            });
            side.usb.borrow_mut().push(m);
        }
        side.build();
        side
    }

    /// Asks KDE Connect again which devices it reaches, and shows them once that changed.
    fn load_phones(self: &Rc<Self>) {
        let me = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let list = phones::kde().await;
            let Some(s) = me.upgrade() else { return };
            if *s.phones.borrow() != list {
                *s.phones.borrow_mut() = list;
                s.queue_devices();
            }
        });
    }

    /// The rows under Devices after Computer: drives and volumes, phones over USB, and the
    /// devices KDE Connect reaches.
    fn device_rows(&self) -> Vec<(&'static str, String, Option<Eject>, Target)> {
        let mut rows: Vec<(&'static str, String, Option<Eject>, Target)> = devices::rows(&self.monitor).into_iter().map(|d| (d.icon, d.name, d.eject.map(Eject::Mount), d.target)).collect();
        if let Some((name, packages)) = phones::waiting() {
            rows.push(("smartphone", name.to_string(), None, Target::Install(packages)));
        }
        for p in self.phones.borrow().iter() {
            let icon = if p.tablet { "tablet" } else { "smartphone" };
            rows.push((icon, p.name.clone(), p.mounted.then(|| Eject::Phone(p.id.clone())), Target::Phone(p.id.clone(), p.name.clone())));
        }
        rows
    }

    pub fn build(&self) {
        self.marking.set(true);
        while let Some(c) = self.list.first_child() {
            self.list.remove(&c);
        }
        let mut targets: Vec<Option<Target>> = Vec::new();
        let home = gio::File::for_path(glib::home_dir());
        let mut places: Vec<(String, String, gio::File)> = vec![("home".into(), "Home".into(), home.clone())];
        for (icon, label, d) in [
            ("desktop_windows", "Desktop", glib::UserDirectory::Desktop),
            ("description", "Documents", glib::UserDirectory::Documents),
            ("download", "Downloads", glib::UserDirectory::Downloads),
            ("music_note", "Music", glib::UserDirectory::Music),
            ("image", "Pictures", glib::UserDirectory::Pictures),
            ("movie", "Videos", glib::UserDirectory::Videos),
        ] {
            if let Some(f) = special(d) {
                places.push((icon.into(), label.into(), f));
            }
            if d == glib::UserDirectory::Downloads {
                places.push(("downloading".into(), "Download Center".into(), crate::downloads::place()));
            }
        }
        places.push(("schedule".into(), "Recent".into(), gio::File::for_uri("recent:///")));
        places.push(("delete".into(), "Trash".into(), gio::File::for_uri("trash:///")));
        self.header("Places", &mut targets);
        for (icon, label, f) in &places {
            self.row(icon, label, None, &mut targets, Target::File(f.clone()));
        }
        let marks: Vec<(gio::File, String)> = bookmarks().into_iter().filter(|(f, _)| !places.iter().any(|(_, _, p)| p.equal(f))).collect();
        if !marks.is_empty() {
            self.header("Bookmarks", &mut targets);
            for (f, label) in marks {
                let icon = if f.is_native() { "folder" } else { "folder_shared" };
                let at = self.list.observe_children().n_items();
                self.row(icon, &label, None, &mut targets, Target::File(f.clone()));
                if let Some(row) = self.list.row_at_index(at as i32) {
                    removable(&row, &f);
                }
            }
        }
        self.header("Devices", &mut targets);
        let row = self.row_widget("hard_drive", "Computer", None, &Target::File(gio::File::for_path("/")), true);
        self.list.append(&row);
        targets.push(Some(Target::File(gio::File::for_path("/"))));
        self.device_start.set(targets.len());
        for (icon, name, eject, target) in self.device_rows() {
            let row = self.row_widget(icon, &name, eject, &target, true);
            self.list.append(&row);
            targets.push(Some(target));
        }
        self.device_count.set(targets.len() - self.device_start.get());
        self.header("Network", &mut targets);
        self.row("lan", "Connect to Server…", None, &mut targets, Target::Connect);
        *self.targets.borrow_mut() = targets;
        self.marking.set(false);
        if let Some(p) = crate::active() {
            self.mark(&p.location());
        }
    }

    fn queue_devices(self: &Rc<Self>) {
        if self.refresh_pending.replace(true) {
            return;
        }
        let me = Rc::downgrade(self);
        glib::idle_add_local_once(move || {
            if let Some(s) = me.upgrade() {
                s.refresh_pending.set(false);
                s.refresh_devices();
            }
        });
    }

    fn refresh_devices(&self) {
        let devices = self.device_rows();
        let start = self.device_start.get();
        self.marking.set(true);
        for _ in 0..self.device_count.get() {
            if let Some(row) = self.list.row_at_index(start as i32) {
                self.list.remove(&row);
            }
        }
        let mut targets = Vec::with_capacity(devices.len());
        for (i, (icon, name, eject, target)) in devices.into_iter().enumerate() {
            let row = self.row_widget(icon, &name, eject, &target, true);
            self.list.insert(&row, (start + i) as i32);
            targets.push(Some(target));
        }
        let count = targets.len();
        self.targets.borrow_mut().splice(start..start + self.device_count.get(), targets);
        self.device_count.set(count);
        self.marking.set(false);
        if let Some(p) = crate::active() {
            self.mark(&p.location());
        }
    }

    fn header(&self, title: &str, targets: &mut Vec<Option<Target>>) {
        let l = kit::ui::text(title, "side-head");
        let row = gtk::ListBoxRow::new();
        row.add_css_class("head");
        row.set_child(Some(&l));
        row.set_activatable(false);
        row.set_selectable(false);
        row.set_focusable(false);
        self.list.append(&row);
        targets.push(None);
    }

    fn row(&self, icon: &str, label: &str, eject: Option<Eject>, targets: &mut Vec<Option<Target>>, target: Target) {
        let row = self.row_widget(icon, label, eject, &target, false);
        self.list.append(&row);
        targets.push(Some(target));
    }

    /// A row of the sidebar. A `device` has its icon in a ring, which shows how full a drive is.
    fn row_widget(&self, icon: &str, label: &str, eject: Option<Eject>, target: &Target, device: bool) -> gtk::ListBoxRow {
        let b = gtk::Box::new(gtk::Orientation::Horizontal, 10);
        let l = kit::ui::text(label, "");
        l.set_hexpand(true);
        l.set_ellipsize(pango::EllipsizeMode::End);
        l.set_xalign(0.0);
        // Mounted drives show how full they are, whichever way they were listed.
        let place = match target {
            Target::File(f) => Some(f.clone()),
            Target::Mount(m) => Some(m.root()),
            Target::Volume(v) => v.get_mount().map(|m| m.root()),
            Target::Connect | Target::Phone(..) | Target::Install(_) => None,
        };
        if device {
            let free = kit::ui::text("", "drive-free");
            free.set_xalign(0.0);
            free.set_ellipsize(pango::EllipsizeMode::End);
            free.set_visible(false);
            b.append(&ring::new(icon, place.as_ref().filter(|f| f.is_native()).map(|f| (f, &free))));
            let col = gtk::Box::new(gtk::Orientation::Vertical, 1);
            col.set_hexpand(true);
            col.set_valign(gtk::Align::Center);
            col.append(&l);
            col.append(&free);
            b.append(&col);
        } else {
            let s = kit::ui::sym(icon);
            s.add_css_class("place-icon");
            b.append(&s);
            b.append(&l);
        }
        if let Some(Eject::Phone(id)) = eject {
            let e = kit::app::control("eject", "");
            e.set_tooltip_text(Some("Disconnect"));
            e.connect_clicked(move |_| {
                let id = id.clone();
                glib::spawn_future_local(async move { phones::close(&id).await });
            });
            b.append(&e);
        } else if let Some(Eject::Mount(m)) = eject {
            let e = kit::app::control("eject", "");
            e.set_tooltip_text(Some(if m.can_eject() { "Eject" } else { "Unmount" }));
            e.connect_clicked(move |_| {
                let op = gtk::MountOperation::new(crate::window().as_ref());
                let done = |r: Result<(), glib::Error>| {
                    if let Err(e) = r {
                        crate::toast(e.message());
                    }
                };
                if m.can_eject() {
                    m.eject_with_operation(gio::MountUnmountFlags::NONE, Some(&op), None::<&gio::Cancellable>, done);
                } else {
                    m.unmount_with_operation(gio::MountUnmountFlags::NONE, Some(&op), None::<&gio::Cancellable>, done);
                }
            });
            b.append(&e);
        }
        let row = place::Place::new();
        row.set_child(Some(&b));
        if device {
            row.add_css_class("device");
        }
        // Files go to any folder here, drives' own among them. Recent holds none itself.
        if let Some(dest) = place.filter(|f| f.uri_scheme().is_none_or(|s| s != "recent" && s != "digit-downloads")) {
            let trash = dest.uri_scheme().is_some_and(|s| s == "trash");
            let drop = gtk::DropTarget::new(gdk::FileList::static_type(), gdk::DragAction::COPY | gdk::DragAction::MOVE);
            let to = dest.clone();
            drop.connect_drop(move |t, v, _, _| {
                let Ok(list) = v.get::<gdk::FileList>() else { return false };
                crate::ops::dropped(list.files(), &to, t.current_event_state().contains(gdk::ModifierType::CONTROL_MASK));
                true
            });
            row.add_controller(drop);
            if !trash {
                let to = dest.clone();
                row.add_controller(crate::ark::target(move || Some(to.clone())));
                row.opens(dest);
            }
        }
        row.upcast()
    }

    fn activate(&self, i: usize) {
        let Some(Some(t)) = self.targets.borrow().get(i).cloned() else { return };
        match t {
            Target::File(f) => crate::go(&f),
            Target::Mount(m) => crate::go(&m.default_location()),
            Target::Volume(v) => {
                if let Some(m) = v.get_mount() {
                    crate::go(&m.root());
                    return;
                }
                // Selection and row activation can both fire for one click.
                if !self.mounting.borrow_mut().insert(v.clone()) {
                    return;
                }
                let op = gtk::MountOperation::new(crate::window().as_ref());
                let vv = v.clone();
                let mounting = self.mounting.clone();
                v.mount(gio::MountMountFlags::NONE, Some(&op), None::<&gio::Cancellable>, move |r| {
                    mounting.borrow_mut().remove(&vv);
                    match r {
                        Ok(()) => {
                            if let Some(m) = vv.get_mount() {
                                crate::go(&m.root());
                            }
                        }
                        Err(e) if e.matches(gio::IOErrorEnum::AlreadyMounted) => {
                            if let Some(m) = vv.get_mount() {
                                crate::go(&m.root());
                            } else {
                                crate::toast(e.message());
                            }
                        }
                        Err(e) => crate::toast(e.message()),
                    }
                });
            }
            Target::Connect => connect(),
            Target::Phone(id, name) => {
                // Selection and row activation can both fire for one click.
                if !self.opening.borrow_mut().insert(id.clone()) {
                    return;
                }
                let opening = self.opening.clone();
                crate::toast(&format!("Opening {name}…"));
                glib::spawn_future_local(async move {
                    let r = phones::open(&id).await;
                    opening.borrow_mut().remove(&id);
                    match r {
                        Ok(f) => crate::go(&f),
                        Err(e) => crate::toast(&format!("Couldn't open {name}: {e}")),
                    }
                });
            }
            Target::Install(packages) => {
                if !self.opening.borrow_mut().insert("install".into()) {
                    return;
                }
                let opening = self.opening.clone();
                crate::toast("Installing phone support…");
                glib::spawn_future_local(async move {
                    let r = phones::install(packages).await;
                    opening.borrow_mut().remove("install");
                    match r {
                        Ok(()) => crate::toast("Phone support is installed. Open Files again to see your phone"),
                        Err(e) => crate::toast(&format!("Couldn't install phone support: {e}")),
                    }
                });
            }
        }
    }

    pub fn mark(&self, loc: &gio::File) {
        let hit = self.targets.borrow().iter().position(|t| match t {
            Some(Target::File(f)) => f.equal(loc),
            Some(Target::Mount(m)) => m.root().equal(loc),
            _ => false,
        });
        self.marking.set(true);
        match hit.and_then(|i| self.list.row_at_index(i as i32)) {
            Some(r) => self.list.select_row(Some(&r)),
            None => self.list.unselect_all(),
        }
        self.marking.set(false);
    }
}

fn removable(row: &gtk::ListBoxRow, file: &gio::File) {
    let Some(line) = row.child().and_then(|c| c.downcast::<gtk::Box>().ok()) else { return };
    let x = kit::app::control("close", "");
    x.add_css_class("place-remove");
    x.set_tooltip_text(Some("Remove from Sidebar"));
    let f = file.clone();
    x.connect_clicked(move |_| crate::side::toggle_bookmark(&f));
    line.append(&x);
    let click = gtk::GestureClick::new();
    click.set_button(3);
    let (f, r) = (file.clone(), row.clone());
    click.connect_pressed(move |g, _, x, y| {
        g.set_state(gtk::EventSequenceState::Claimed);
        let (open, gone) = (f.clone(), f.clone());
        crate::popup::show(
            &r,
            x,
            y,
            vec![
                crate::popup::run("tab", "Open in New Tab", move || crate::new_tab(&open)),
                crate::popup::Item::Sep,
                crate::popup::run("bookmark_remove", "Remove from Sidebar", move || crate::side::toggle_bookmark(&gone)),
            ],
        );
    });
    row.add_controller(click);
}

fn address(text: &str) -> Option<String> {
    let uri = text.trim();
    let (scheme, rest) = uri.split_once("://")?;
    let known = ["sftp", "ssh", "smb", "ftp", "ftps", "dav", "davs", "afp", "nfs", "webdav", "webdavs"].contains(&scheme.to_lowercase().as_str());
    (known && !rest.trim_matches('/').is_empty()).then(|| uri.to_string())
}

fn connect() {
    let hint = kit::ui::text("sftp://user@host/path · smb://server/share · ftp://host · dav://host", "sub");
    hint.set_wrap(true);
    crate::ops::ask_name("Connect to Server", "sftp://", "Connect", false, Some(hint.upcast()), |text, _| {
        let Some(uri) = address(&text) else {
            crate::toast("Use an address like sftp://user@host");
            return false;
        };
        let f = gio::File::for_uri(&uri);
        let op = gtk::MountOperation::new(crate::window().as_ref());
        let target = f.clone();
        f.mount_enclosing_volume(gio::MountMountFlags::NONE, Some(&op), None::<&gio::Cancellable>, move |r| match r {
            Ok(()) => crate::go(&target),
            Err(e) if e.matches(gio::IOErrorEnum::AlreadyMounted) => crate::go(&target),
            Err(e) => crate::toast(&format!("Couldn't connect: {}", e.message())),
        });
        true
    });
}

#[cfg(test)]
mod tests {
    use super::address;

    #[test]
    fn server_addresses_keep_their_slashes_and_spaces() {
        assert_eq!(address(" smb://192.168.69.20/shares ").as_deref(), Some("smb://192.168.69.20/shares"));
        assert_eq!(address("smb://nas/My Share").as_deref(), Some("smb://nas/My Share"));
        assert_eq!(address("SFTP://user@host/path").as_deref(), Some("SFTP://user@host/path"));
        for bad in ["", "sftp://", "smb:///", "192.168.69.20/shares", "http://host", "smb:/host"] {
            assert_eq!(address(bad), None, "{bad:?}");
        }
    }
}
