use crate::app::App;
use crate::popmenu::{self, Row};
use gtk::{gdk, glib, prelude::*};
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::{Rc, Weak};
use std::time::Duration;
use zbus::message::Header;
use zbus::object_server::SignalEmitter;
use zbus::{OwnedVariant as OwnedValue, Variant as Value};

const WATCHER: &str = "org.kde.StatusNotifierWatcher";
const WPATH: &str = "/StatusNotifierWatcher";
const ITEM: &str = "org.kde.StatusNotifierItem";
const MENU: &str = "com.canonical.dbusmenu";
const MAX: usize = 12;

#[derive(Clone)]
pub struct Item {
    pub key: String,
    bus: String,
    owner: String,
    path: String,
    pub id: String,
    pub title: String,
    pub icon: Option<gdk::Paintable>,
    menu: Option<String>,
    is_menu: bool,
    pub status: String,
}

struct Watcher {
    items: Vec<String>,
}

#[zbus::interface(name = "org.kde.StatusNotifierWatcher")]
impl Watcher {
    async fn register_status_notifier_item(&mut self, service: &str, #[zbus(header)] hdr: Header<'_>, #[zbus(signal_emitter)] emitter: SignalEmitter<'_>) {
        let sender = hdr.sender().map(|s| s.to_string()).unwrap_or_default();
        let full = if service.starts_with('/') { format!("{sender}{service}") } else if service.contains('/') { service.to_string() } else { format!("{service}/StatusNotifierItem") };
        if full.len() > 255 || self.items.len() >= 64 || self.items.contains(&full) {
            return;
        }
        self.items.push(full.clone());
        let _ = Self::status_notifier_item_registered(&emitter, &full).await;
    }

    async fn register_status_notifier_host(&mut self, _service: &str, #[zbus(signal_emitter)] emitter: SignalEmitter<'_>) {
        let _ = Self::status_notifier_host_registered(&emitter).await;
    }

    #[zbus(property)]
    fn registered_status_notifier_items(&self) -> Vec<String> {
        self.items.clone()
    }

    #[zbus(property)]
    fn is_status_notifier_host_registered(&self) -> bool {
        true
    }

    #[zbus(property)]
    fn protocol_version(&self) -> i32 {
        0
    }

    #[zbus(signal)]
    async fn status_notifier_item_registered(emitter: &SignalEmitter<'_>, service: &str) -> zbus::Result<()>;

    #[zbus(signal)]
    async fn status_notifier_item_unregistered(emitter: &SignalEmitter<'_>, service: &str) -> zbus::Result<()>;

    #[zbus(signal)]
    async fn status_notifier_host_registered(emitter: &SignalEmitter<'_>) -> zbus::Result<()>;
}

thread_local! {
    static CONN: RefCell<Option<zbus::Connection>> = const { RefCell::new(None) };
    /// The item whose menu was opened last, and that menu's number.
    static SHOWN: RefCell<Option<(String, u64)>> = const { RefCell::new(None) };
}

async fn within<T>(ms: u64, f: impl std::future::Future<Output = T>) -> Option<T> {
    let f = std::pin::pin!(f);
    let t = std::pin::pin!(glib::timeout_future(Duration::from_millis(ms)));
    match futures_util::future::select(f, t).await {
        futures_util::future::Either::Left((v, _)) => Some(v),
        _ => None,
    }
}

fn split(key: &str) -> (String, String) {
    match key.find('/') {
        Some(i) => (key[..i].to_string(), key[i..].to_string()),
        None => (key.to_string(), "/StatusNotifierItem".to_string()),
    }
}

fn string(map: &HashMap<String, OwnedValue>, k: &str) -> String {
    map.get(k).and_then(|v| v.downcast_ref::<String>().ok()).unwrap_or_default()
}

fn pixmap_len(w: i32, h: i32, len: usize) -> Option<usize> {
    if !(1..=1024).contains(&w) || !(1..=1024).contains(&h) {
        return None;
    }
    let size = (w as usize).checked_mul(h as usize)?.checked_mul(4)?;
    (len >= size).then_some(size)
}

fn pixmap(map: &HashMap<String, OwnedValue>, k: &str, want: i32) -> Option<gdk::Paintable> {
    let v = map.get(k)?.try_clone().ok()?;
    let list: Vec<(i32, i32, Vec<u8>)> = Vec::try_from(v).ok()?;
    let pick = list.iter().filter(|(w, h, d)| pixmap_len(*w, *h, d.len()).is_some()).min_by_key(|(w, _, _)| if *w >= want { *w - want } else { 10_000 + want - *w })?;
    let (w, h, data) = pick;
    let size = pixmap_len(*w, *h, data.len())?;
    let mut rgba = Vec::with_capacity(size);
    for px in data[..size].chunks_exact(4) {
        rgba.extend_from_slice(&[px[1], px[2], px[3], px[0]]);
    }
    let bytes = glib::Bytes::from_owned(rgba);
    Some(gdk::MemoryTexture::new(*w, *h, gdk::MemoryFormat::R8g8b8a8, &bytes, *w as usize * 4).upcast())
}

pub(super) async fn file_icon(path: String, px: i32) -> Option<gdk::Texture> {
    let (w, h, stride, alpha, bytes) = gtk::gio::spawn_blocking(move || {
        let pb = gtk::gdk_pixbuf::Pixbuf::from_file_at_scale(path, px, px, true).ok()?;
        Some((pb.width(), pb.height(), pb.rowstride(), pb.has_alpha(), pb.read_pixel_bytes().as_ref().to_vec()))
    }).await.ok()??;
    let format = if alpha { gdk::MemoryFormat::R8g8b8a8 } else { gdk::MemoryFormat::R8g8b8 };
    Some(gdk::MemoryTexture::new(w, h, format, &glib::Bytes::from_owned(bytes), stride as usize).upcast())
}

async fn named(name: &str, theme_path: &str, px: i32, scale: i32) -> Option<gdk::Paintable> {
    if name.is_empty() {
        return None;
    }
    if name.starts_with('/') && std::path::Path::new(name).is_file() {
        return file_icon(name.to_string(), px * scale).await.map(|t| t.upcast());
    }
    if !theme_path.is_empty() {
        for ext in ["png", "svg"] {
            let p = std::path::Path::new(theme_path).join(format!("{name}.{ext}"));
            if p.is_file() {
                return file_icon(p.to_string_lossy().into_owned(), px * scale).await.map(|t| t.upcast());
            }
        }
    }
    let display = gdk::Display::default()?;
    let theme = gtk::IconTheme::for_display(&display);
    theme.has_icon(name).then(|| theme.lookup_icon(name, &[], px, scale, gtk::TextDirection::Ltr, gtk::IconLookupFlags::empty()).upcast())
}

async fn load(conn: &zbus::Connection, key: &str) -> Option<Item> {
    let (bus, path) = split(key);
    let props = zbus::fdo::PropertiesProxy::builder(conn).destination(bus.clone()).path(path.clone()).cache_properties(zbus::proxy::CacheProperties::No).build().await.ok()?;
    let iface = zbus::names::InterfaceName::try_from(ITEM).ok()?;
    let map = within(900, props.get_all(iface)).await?.ok()?;
    let owner = if bus.starts_with(':') {
        bus.clone()
    } else {
        let dbus = zbus::fdo::DBusProxy::new(conn).await.ok()?;
        let name = zbus::names::BusName::try_from(bus.clone()).ok()?;
        within(500, dbus.get_name_owner(name)).await.and_then(|r| r.ok()).map(|o| o.to_string()).unwrap_or_default()
    };
    let status = string(&map, "Status");
    let attention = status == "NeedsAttention";
    let scale = gdk::Display::default().and_then(|d| d.monitors().item(0)).and_then(|m| m.downcast::<gdk::Monitor>().ok()).map(|m| m.scale_factor()).unwrap_or(1);
    let want = 20 * scale;
    let theme_path = string(&map, "IconThemePath");
    let mut icon = if attention { named(&string(&map, "AttentionIconName"), &theme_path, 20, scale).await.or_else(|| pixmap(&map, "AttentionIconPixmap", want)) } else { None };
    if icon.is_none() {
        icon = named(&string(&map, "IconName"), &theme_path, 20, scale).await.or_else(|| pixmap(&map, "IconPixmap", want));
    }
    let menu = map.get("Menu").and_then(|v| v.downcast_ref::<zbus::ObjectPath>().ok()).map(|p| p.to_string()).filter(|p| p != "/");
    let is_menu = map.get("ItemIsMenu").and_then(|v| v.downcast_ref::<bool>().ok()).unwrap_or(false);
    let title = title_of(map.get("ToolTip").and_then(|v| v.try_clone().ok()), string(&map, "Title"));
    Some(Item { key: key.to_string(), bus, owner, path, id: string(&map, "Id"), title, icon, menu, is_menu, status })
}

/// The text an item shows on hover: its tooltip's title, or else its own title.
fn title_of(tooltip: Option<OwnedValue>, title: String) -> String {
    let tip = tooltip.and_then(|v| <(String, Vec<(i32, i32, Vec<u8>)>, String, String)>::try_from(v).ok()).map(|t| t.2).filter(|t| !t.is_empty());
    tip.unwrap_or(title).chars().take(64).collect()
}

/// Reads only an item's title, for the tooltip and title updates some apps (download progress,
/// for one) send every second: reloading the whole item would decode its icon each time.
async fn load_title(conn: &zbus::Connection, key: &str) -> Option<String> {
    let (bus, path) = split(key);
    let props = zbus::fdo::PropertiesProxy::builder(conn).destination(bus).path(path).cache_properties(zbus::proxy::CacheProperties::No).build().await.ok()?;
    let iface = zbus::names::InterfaceName::try_from(ITEM).ok()?;
    let tooltip = within(900, props.get(iface.clone(), "ToolTip")).await.and_then(|r| r.ok());
    let title = within(900, props.get(iface, "Title")).await.and_then(|r| r.ok()).and_then(|v| String::try_from(v).ok()).unwrap_or_default();
    Some(title_of(tooltip, title))
}

fn publish(app: &App, list: &[Item]) {
    let shown: Vec<Item> = list.iter().filter(|i| i.status != "Passive").take(MAX).cloned().collect();
    *app.sni.borrow_mut() = shown;
    // The menu of an app that quit has nothing behind it anymore.
    let gone = SHOWN.with(|s| s.borrow_mut().take_if(|(key, _)| !list.iter().any(|i| i.key == *key)));
    if let Some((_, session)) = gone {
        popmenu::end(session);
    }
    for n in app.notches.borrow().iter() {
        n.restrip();
    }
}

async fn serve(conn: &zbus::Connection) -> bool {
    if conn.object_server().at(WPATH, Watcher { items: Vec::new() }).await.is_err() {
        return false;
    }
    let ok = matches!(conn.request_name_with_flags(WATCHER, zbus::fdo::RequestNameFlags::DO_NOT_QUEUE).await, Ok(zbus::fdo::RequestNameReply::PrimaryOwner));
    if !ok {
        let _ = conn.object_server().remove::<Watcher, _>(WPATH).await;
    }
    ok
}

async fn register(conn: &zbus::Connection, host: &str) -> Vec<String> {
    let Ok(watcher) = zbus::Proxy::new_owned(conn.clone(), WATCHER, WPATH, WATCHER).await else { return Vec::new() };
    let _ = within(1500, watcher.call_method("RegisterStatusNotifierHost", &(host,))).await;
    within(1500, watcher.get_property::<Vec<String>>("RegisteredStatusNotifierItems")).await.and_then(|r| r.ok()).unwrap_or_default()
}

async fn forget(conn: &zbus::Connection, key: &str) {
    let Ok(iface) = conn.object_server().interface::<_, Watcher>(WPATH).await else { return };
    let removed = {
        let mut w = iface.get_mut().await;
        let before = w.items.len();
        w.items.retain(|k| k != key);
        before != w.items.len()
    };
    if removed {
        let _ = Watcher::status_notifier_item_unregistered(iface.signal_emitter(), key).await;
    }
}

pub fn start(app: &Rc<App>) {
    if !app.cfg.tray {
        return;
    }
    let weak: Weak<App> = Rc::downgrade(app);
    glib::spawn_future_local(async move {
        let mut wait = 1;
        loop {
            if weak.upgrade().is_none() { break; }
            watch(&weak).await;
            CONN.with(|c| *c.borrow_mut() = None);
            glib::timeout_future(Duration::from_secs(wait)).await;
            wait = (wait * 2).min(30);
        }
    });
}

async fn watch(weak: &Weak<App>) {
    let Ok(conn) = crate::bus::session().await else { return };
    CONN.with(|c| *c.borrow_mut() = Some(conn.clone()));
    let host = format!("org.kde.StatusNotifierHost-{}", std::process::id());
    let _ = conn.request_name(host.as_str()).await;
    let Ok(dbus) = zbus::fdo::DBusProxy::new(&conn).await else { return };
    let mut own = false;
    if !dbus.name_has_owner(zbus::names::BusName::try_from(WATCHER).unwrap()).await.unwrap_or(false) {
        own = serve(&conn).await;
    }
    // Before the list is read: an app that registers in between would be missed.
    let rule = |iface: &'static str| zbus::MatchRule::builder().msg_type(zbus::message::Type::Signal).interface(iface).build();
    let streams: Vec<_> = {
        let mut v = Vec::new();
        for iface in [WATCHER, ITEM, "org.freedesktop.DBus"] {
            if let Ok(r) = rule(iface) {
                if let Ok(s) = zbus::MessageStream::for_match_rule(r, &conn, std::num::NonZeroUsize::new(64)).await {
                    v.push(s);
                }
            }
        }
        v
    };
    let all = kit::signals::drained(futures_util::stream::select_all(streams));
    let keys = register(&conn, &host).await;
    let mut items: Vec<Item> = Vec::new();
    for k in keys.iter().take(32) {
        if let Some(i) = load(&conn, k).await {
            items.push(i);
        }
    }
    let Some(app) = weak.upgrade() else { return };
    publish(&app, &items);
    drop(app);
    while let Ok(msg) = all.recv().await {
        let Ok(msg) = msg else { continue };
        let header = msg.header();
        let member = header.member().map(|m| m.to_string()).unwrap_or_default();
        let iface = header.interface().map(|i| i.to_string()).unwrap_or_default();
        let sender = header.sender().map(|s| s.to_string()).unwrap_or_default();
        let mut changed = false;
        match (iface.as_str(), member.as_str()) {
            (WATCHER, "StatusNotifierItemRegistered") => {
                if let Ok(key) = msg.body().deserialize::<String>() {
                    if !items.iter().any(|i| i.key == key) {
                        if let Some(i) = load(&conn, &key).await {
                            items.push(i);
                            changed = true;
                        }
                    }
                }
            }
            (WATCHER, "StatusNotifierItemUnregistered") => {
                if let Ok(key) = msg.body().deserialize::<String>() {
                    let before = items.len();
                    items.retain(|i| i.key != key);
                    changed = before != items.len();
                }
            }
            (ITEM, m) if m.starts_with("New") => {
                glib::timeout_future(Duration::from_millis(120)).await;
                let keys: Vec<String> = items.iter().filter(|i| i.owner == sender || i.bus == sender).map(|i| i.key.clone()).collect();
                let text_only = matches!(m, "NewToolTip" | "NewTitle");
                for k in keys {
                    if text_only {
                        // Only the text moved: keep the icon, and leave the bar alone if it reads the same.
                        if let Some(title) = load_title(&conn, &k).await
                            && let Some(slot) = items.iter_mut().find(|i| i.key == k)
                            && slot.title != title
                        {
                            slot.title = title;
                            changed = true;
                        }
                        continue;
                    }
                    if let Some(fresh) = load(&conn, &k).await {
                        if let Some(slot) = items.iter_mut().find(|i| i.key == k) {
                            *slot = fresh;
                            changed = true;
                        }
                    }
                }
            }
            ("org.freedesktop.DBus", "NameOwnerChanged") => {
                let Ok((name, _old, new)) = msg.body().deserialize::<(String, String, String)>() else { continue };
                if name == WATCHER {
                    if new.is_empty() && !own {
                        own = serve(&conn).await;
                        items.clear();
                        changed = true;
                    } else if !new.is_empty() && !own {
                        let keys = register(&conn, &host).await;
                        items.clear();
                        for k in keys.iter().take(32) {
                            if let Some(i) = load(&conn, k).await {
                                items.push(i);
                            }
                        }
                        changed = true;
                    }
                } else if new.is_empty() {
                    let gone: Vec<String> = items.iter().filter(|i| i.owner == name || i.bus == name).map(|i| i.key.clone()).collect();
                    if !gone.is_empty() {
                        items.retain(|i| !gone.contains(&i.key));
                        changed = true;
                    }
                    if own {
                        let stale: Vec<String> = match conn.object_server().interface::<_, Watcher>(WPATH).await {
                            Ok(iface) => iface.get().await.items.iter().filter(|k| split(k).0 == name).cloned().collect(),
                            Err(_) => Vec::new(),
                        };
                        for k in stale {
                            forget(&conn, &k).await;
                        }
                    }
                }
            }
            _ => {}
        }
        if changed {
            let Some(app) = weak.upgrade() else { break };
            publish(&app, &items);
        }
    }
}
fn label(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut chars = raw.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '_' {
            if chars.peek() == Some(&'_') {
                out.push('_');
                chars.next();
            }
            continue;
        }
        out.push(c);
    }
    out
}

#[derive(zbus::Type, serde::Deserialize, zbus::Variant, zbus::OwnedVariant)]
struct Node {
    id: i32,
    props: HashMap<String, OwnedValue>,
    kids: Vec<OwnedValue>,
}

/// The rows of a menu, and of the menus in it. `click` is told the id of the one picked.
fn rows(node: &Node, click: &Rc<dyn Fn(i32)>) -> Vec<Row> {
    let mut out = Vec::new();
    for kid in &node.kids {
        let Ok(v) = kid.try_clone() else { continue };
        let Ok(child) = Node::try_from(v) else { continue };
        let get_s = |k: &str| child.props.get(k).and_then(|v| v.downcast_ref::<String>().ok());
        let get_b = |k: &str| child.props.get(k).and_then(|v| v.downcast_ref::<bool>().ok());
        if get_b("visible") == Some(false) {
            continue;
        }
        if get_s("type").as_deref() == Some("separator") {
            if !matches!(out.last(), None | Some(Row::Sep)) {
                out.push(Row::Sep);
            }
            continue;
        }
        let text = label(&get_s("label").unwrap_or_default());
        if text.is_empty() {
            continue;
        }
        let toggle = get_s("toggle-type").unwrap_or_default();
        let on = child.props.get("toggle-state").and_then(|v| v.downcast_ref::<i32>().ok()).unwrap_or(0) == 1;
        let mark = match (toggle.as_str(), on) {
            ("checkmark" | "radio", true) => "✓  ",
            ("checkmark" | "radio", false) => "    ",
            _ => "",
        };
        let row = if get_s("children-display").as_deref() == Some("submenu") || !child.kids.is_empty() {
            Row::sub(format!("{mark}{text}"), rows(&child, click))
        } else {
            let (click, id) = (click.clone(), child.id);
            Row::item(format!("{mark}{text}"), move || click(id))
        };
        out.push(row.id(child.id).off(!get_b("enabled").unwrap_or(true)));
    }
    while matches!(out.last(), Some(Row::Sep)) {
        out.pop();
    }
    out
}

/// Tells the app what happened to one of its rows, or to the menu itself (0).
async fn tell(menu: &zbus::Proxy<'static>, id: i32, what: &str) {
    let stamp = (glib::monotonic_time() / 1000) as u32;
    let _ = within(1500, menu.call_method("Event", &(id, what, Value::from(0i32), stamp))).await;
}

async fn layout(menu: &zbus::Proxy<'static>, click: &Rc<dyn Fn(i32)>) -> Option<Vec<Row>> {
    let names: Vec<&str> = Vec::new();
    let (_, root) = within(1500, menu.call::<_, _, (u32, Node)>("GetLayout", &(0i32, -1i32, names))).await?.ok()?;
    Some(rows(&root, click))
}

/// Ends its task when it goes.
struct Task(Option<glib::JoinHandle<()>>);

impl Drop for Task {
    fn drop(&mut self) {
        if let Some(task) = self.0.take() {
            task.abort();
        }
    }
}

/// Asks for a new layout whenever the app says its menu changed.
async fn listen(conn: &zbus::Connection, owner: &str, path: &str, ask: async_channel::Sender<()>) -> Task {
    let stream = async {
        let rule = zbus::MatchRule::builder().msg_type(zbus::message::Type::Signal).sender(owner.to_string()).path(path.to_string()).interface(MENU).build().ok()?;
        zbus::MessageStream::for_match_rule(rule, conn, std::num::NonZeroUsize::new(64)).await.ok()
    }.await;
    Task(stream.map(|mut stream| glib::spawn_future_local(async move {
        while let Some(msg) = futures_util::StreamExt::next(&mut stream).await {
            let changed = msg.is_ok_and(|m| m.header().member().is_some_and(|m| matches!(m.as_str(), "LayoutUpdated" | "ItemsPropertiesUpdated")));
            if changed {
                // One waiting is enough: it reads everything there is by then.
                let _ = ask.try_send(());
            }
        }
    })))
}

pub fn menu(app: &Rc<App>, index: usize, monitor: Option<gdk::Monitor>, x: f64, y: f64) {
    let Some(item) = app.sni.borrow().get(index).cloned() else { return };
    let Some(conn) = CONN.with(|c| c.borrow().clone()) else { return };
    let Some(path) = item.menu.clone() else { return };
    let app = app.clone();
    glib::spawn_future_local(async move {
        let Ok(proxy) = zbus::Proxy::new_owned(conn.clone(), item.bus.clone(), path.clone(), MENU).await else { return };
        let (ask, asked) = async_channel::bounded(1);
        // Listening comes first, so nothing that changes while the menu is read goes unseen.
        let task = listen(&conn, &item.owner, &path, ask.clone()).await;
        let _ = within(400, proxy.call_method("AboutToShow", &(0i32,))).await;
        let click: Rc<dyn Fn(i32)> = {
            let proxy = proxy.clone();
            Rc::new(move |id| {
                let proxy = proxy.clone();
                glib::spawn_future_local(async move { tell(&proxy, id, "clicked").await });
            })
        };
        let Some(list) = layout(&proxy, &click).await else {
            popmenu::settle();
            return;
        };
        let live = popmenu::Live {
            opened: {
                let proxy = proxy.clone();
                Box::new(move |id| {
                    let _keep = &task;
                    let (proxy, ask) = (proxy.clone(), ask.clone());
                    glib::spawn_future_local(async move {
                        if id != 0 {
                            // Many apps fill a submenu only now. Not all of them say so, so look anyway.
                            let _ = within(1500, proxy.call_method("AboutToShow", &(id,))).await;
                            let _ = ask.try_send(());
                        }
                        tell(&proxy, id, "opened").await;
                    });
                })
            },
            closed: {
                let proxy = proxy.clone();
                Box::new(move |id| {
                    let proxy = proxy.clone();
                    glib::spawn_future_local(async move {
                        // After the click that closed it: an app may drop the menu's rows once it's closed.
                        glib::timeout_future(Duration::from_millis(150)).await;
                        tell(&proxy, id, "closed").await;
                    });
                })
            },
        };
        let title = if item.title.is_empty() { item.id.clone() } else { item.title.clone() };
        let Some(session) = popmenu::show_live(&app, monitor, x, y, &title, list, live) else { return };
        SHOWN.with(|s| *s.borrow_mut() = Some((item.key.clone(), session)));
        // Ends with the menu, which holds the other end.
        while asked.recv().await.is_ok() {
            glib::timeout_future(Duration::from_millis(40)).await;
            kit::signals::pending(&asked);
            let Some(list) = layout(&proxy, &click).await else { continue };
            if !popmenu::refresh(session, list) {
                break;
            }
        }
    });
}

pub fn activate(app: &Rc<App>, index: usize, monitor: Option<gdk::Monitor>, x: f64, y: f64, secondary: bool) {
    let Some(item) = app.sni.borrow().get(index).cloned() else { return };
    if item.is_menu && !secondary {
        menu(app, index, monitor, x, y);
        return;
    }
    let Some(conn) = CONN.with(|c| c.borrow().clone()) else { return };
    let app = app.clone();
    glib::spawn_future_local(async move {
        let Ok(proxy) = zbus::Proxy::new_owned(conn, item.bus.clone(), item.path.clone(), ITEM).await else { return };
        let method = if secondary { "SecondaryActivate" } else { "Activate" };
        let ok = matches!(within(1200, proxy.call_method(method, &(x as i32, y as i32))).await, Some(Ok(_)));
        if !ok && !secondary && item.menu.is_some() {
            menu(&app, index, monitor, x, y);
        } else {
            popmenu::settle();
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn node(id: i32, props: &[(&str, Value<'_>)], kids: Vec<Node>) -> Node {
        Node { id, props: props.iter().map(|(k, v)| (k.to_string(), v.try_to_owned().unwrap())).collect(), kids: kids.into_iter().map(|k| Value::from(k).try_to_owned().unwrap()).collect() }
    }

    fn named(id: i32, label: &str, kids: Vec<Node>) -> Node {
        node(id, &[("label", label.into())], kids)
    }

    fn seen(rows: &[Row], depth: usize, out: &mut Vec<String>) {
        for r in rows {
            match r {
                Row::Sep => out.push(format!("{}-", ">".repeat(depth))),
                Row::Item { id, label, enabled, sub, .. } => {
                    out.push(format!("{}{id} {label}{}{}", ">".repeat(depth), if *enabled { "" } else { " off" }, if sub.is_some() { " +" } else { "" }));
                    if let Some(sub) = sub {
                        seen(sub, depth + 1, out);
                    }
                }
            }
        }
    }

    #[test]
    fn a_menu_in_a_menu_keeps_its_rows_to_itself() {
        let line = |id| node(id, &[("type", "separator".into())], Vec::new());
        let root = named(0, "", vec![
            line(1),
            named(2, "_Open", Vec::new()),
            named(3, "More", vec![named(4, "Inside", vec![named(5, "Deep", Vec::new())]), line(6)]),
            line(7),
            line(8),
            node(9, &[("label", "Later".into()), ("children-display", "submenu".into()), ("enabled", false.into())], Vec::new()),
            node(10, &[("label", "Gone".into()), ("visible", false.into())], Vec::new()),
            node(11, &[("label", "On".into()), ("toggle-type", "checkmark".into()), ("toggle-state", 1i32.into())], Vec::new()),
            line(12),
        ]);
        let picked = Rc::new(std::cell::Cell::new(0));
        let click: Rc<dyn Fn(i32)> = { let picked = picked.clone(); Rc::new(move |id| picked.set(id)) };
        let rows = rows(&root, &click);
        let mut out = Vec::new();
        seen(&rows, 0, &mut out);
        assert_eq!(out, ["2 Open", "3 More +", ">4 Inside +", ">>5 Deep", "-", "9 Later off +", "11 ✓  On"]);
        let Row::Item { act, .. } = &rows[0] else { panic!() };
        act();
        assert_eq!(picked.get(), 2);
    }

    #[test]
    fn rejects_invalid_pixmap_sizes_and_short_buffers() {
        for (w, h, len) in [(65536, 16384, 0), (0, 20, 1600), (-1, 20, 1600), (20, 0, 1600), (1025, 1, 4100), (1, 1025, 4100), (20, 20, 1599), (i32::MAX, i32::MAX, usize::MAX)] {
            assert_eq!(pixmap_len(w, h, len), None);
        }
        assert_eq!(pixmap_len(20, 20, 1600), Some(1600));
        assert_eq!(pixmap_len(20, 20, 1604), Some(1600));
        assert_eq!(pixmap_len(1024, 1024, 4_194_304), Some(4_194_304));
    }
}
