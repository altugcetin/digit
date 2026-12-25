use crate::app::App;
use gtk::{glib, prelude::*};
use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::{Duration, Instant};

pub use kit::send::{Peer as Device, Via};

#[derive(Clone, Debug, PartialEq)]
pub enum Status {
    Asking(String),
    Sending(String),
    Sent(String),
    Failed(String),
}

#[derive(Default)]
struct Shared {
    devices: Vec<Device>,
    scanning: bool,
    scanned: Option<Instant>,
    status: Option<Status>,
}

thread_local! {
    static STATE: RefCell<Shared> = RefCell::new(Shared::default());
}

pub fn devices() -> Vec<Device> {
    STATE.with(|s| s.borrow().devices.clone())
}

pub fn scanning() -> bool {
    STATE.with(|s| s.borrow().scanning)
}

pub fn status() -> Option<Status> {
    STATE.with(|s| s.borrow().status.clone())
}

pub fn scan(app: &Rc<App>) {
    let fresh = STATE.with(|s| {
        let s = s.borrow();
        s.scanning || s.scanned.is_some_and(|t| t.elapsed() < Duration::from_secs(20))
    });
    if fresh {
        return;
    }
    STATE.with(|s| s.borrow_mut().scanning = true);
    let weak = Rc::downgrade(app);
    glib::spawn_future_local(async move {
        let (local, kde) = futures_util::join!(async { gtk::gio::spawn_blocking(kit::send::discover).await.unwrap_or_default() }, kit::send::kde());
        STATE.with(|s| {
            let mut s = s.borrow_mut();
            s.devices = kde.into_iter().chain(local).collect();
            s.scanning = false;
            s.scanned = Some(Instant::now());
        });
        if let Some(app) = weak.upgrade() {
            app.redraw();
        }
    });
}

fn set_status(app: &std::rc::Weak<App>, status: Option<Status>) {
    STATE.with(|s| s.borrow_mut().status = status);
    if let Some(app) = app.upgrade() {
        app.redraw();
    }
}

pub fn failed(app: &Rc<App>, message: &str) {
    finish(Rc::downgrade(app), Status::Failed(message.into()));
}

/// Shows how it ended for a few seconds.
fn finish(weak: std::rc::Weak<App>, status: Status) {
    set_status(&weak, Some(status.clone()));
    glib::timeout_add_local_once(Duration::from_secs(8), move || {
        if STATE.with(|s| s.borrow().status.as_ref() == Some(&status)) {
            set_status(&weak, None);
        }
    });
}

pub fn send(app: &Rc<App>, device: &Device, files: Vec<PathBuf>) {
    if files.is_empty() {
        return;
    }
    let weak = Rc::downgrade(app);
    let name = device.name.clone();
    set_status(&weak, Some(Status::Asking(name.clone())));
    match device.via.clone() {
        Via::KdeConnect { id } => {
            glib::spawn_future_local(async move {
                let ok = kit::send::kde_send(&id, &files).await;
                finish(weak, if ok { Status::Sent(name) } else { Status::Failed("KDE Connect couldn't send".into()) });
            });
        }
        Via::LocalSend { ip, port, https, fingerprint } => {
            let (tx, rx) = async_channel::unbounded::<Status>();
            let _ = std::thread::Builder::new().name("digit-share".into()).spawn(move || {
                let progress = |f: String| {
                    let _ = tx.send_blocking(Status::Sending(f));
                };
                let result = kit::send::localsend(&ip, port, https, &fingerprint, &files, &progress);
                let _ = tx.send_blocking(match result {
                    Ok(()) => Status::Sent(name),
                    Err(e) => Status::Failed(e),
                });
            });
            glib::spawn_future_local(async move {
                while let Ok(status) = rx.recv().await {
                    match status {
                        Status::Sent(_) | Status::Failed(_) => finish(weak.clone(), status),
                        _ => set_status(&weak, Some(status)),
                    }
                }
            });
        }
    }
}

#[derive(Clone)]
pub struct Sender {
    pub name: String,
    pub info: gtk::gio::AppInfo,
    pub icon: Option<gtk::gdk::Paintable>,
}

/// Apps that send files their own way. LocalSend and KDE Connect devices are found directly.
const KNOWN: &[(&str, &str)] = &[
    ("blip", "Blip"),
    ("warpinator", "Warpinator"),
    ("nozwock.packet", "Packet"),
    ("rquickshare", "RQuickShare"),
    ("quickshare", "Quick Share"),
    ("drey.warp", "Warp"),
    ("blueman-sendto", "Bluetooth"),
    ("bluetooth-sendto", "Bluetooth"),
    ("telegram", "Telegram"),
];

thread_local! {
    static SENDERS: RefCell<Option<Vec<Sender>>> = const { RefCell::new(None) };
}

pub fn senders() -> Vec<Sender> {
    if let Some(list) = SENDERS.with(|s| s.borrow().clone()) {
        return list;
    }
    let theme = gtk::gdk::Display::default().map(|d| gtk::IconTheme::for_display(&d));
    let mut list: Vec<Sender> = Vec::new();
    for info in gtk::gio::AppInfo::all() {
        let id = info.id().map(|i| i.to_lowercase()).unwrap_or_default();
        let Some((_, label)) = KNOWN.iter().find(|(k, _)| id.contains(k)) else { continue };
        if list.iter().any(|s| s.name == *label) {
            continue;
        }
        let icon = match (info.icon(), &theme) {
            (Some(i), Some(t)) => Some(t.lookup_by_gicon(&i, 48, 2, gtk::TextDirection::Ltr, gtk::IconLookupFlags::empty()).upcast()),
            _ => None,
        };
        list.push(Sender { name: label.to_string(), info, icon });
    }
    SENDERS.with(|s| *s.borrow_mut() = Some(list.clone()));
    list
}

pub fn forget_senders() {
    SENDERS.with(|s| s.borrow_mut().take());
}

pub fn send_with(app: &Rc<App>, sender: &Sender, files: Vec<PathBuf>) {
    let context = gtk::gdk::Display::default().map(|d| d.app_launch_context());
    if let Some(c) = &context {
        crate::apps::prepare(c.upcast_ref());
    }
    let ctx = context.as_ref().map(|c| c.upcast_ref::<gtk::gio::AppLaunchContext>());
    let info = &sender.info;
    let gfiles: Vec<gtk::gio::File> = files.iter().map(gtk::gio::File::for_path).collect();
    let result = if !gfiles.is_empty() && info.supports_files() {
        info.launch(&gfiles, ctx)
    } else if !gfiles.is_empty() && info.supports_uris() {
        let uris: Vec<String> = gfiles.iter().map(|f| f.uri().to_string()).collect();
        let refs: Vec<&str> = uris.iter().map(String::as_str).collect();
        info.launch_uris(&refs, ctx)
    } else {
        info.launch(&[], ctx)
    };
    if let Err(e) = result {
        failed(app, &e.to_string());
    }
}
