//! The Network page's own part: the connection the computer is online through with its DNS, the
//! other wired and VPN connections, and every connection's settings. The Wi-Fi networks under
//! them are in `wifi`.

use crate::ui;
use gtk::{glib, prelude::*};
use kit::nmconf::{self, Encrypted, Ip, Kind, Line, Lines, Mac, Method, Setup};
use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};

pub struct Net {
    root: glib::WeakRef<gtk::Widget>,
    main: gtk::Box,
    others_head: gtk::Label,
    others: gtk::Box,
    lines: RefCell<Lines>,
    shape: RefCell<String>,
    /// "Custom" was chosen for the DNS, with no servers typed yet.
    custom: Cell<bool>,
    /// Servers are being typed, which nothing may redraw.
    typing: Cell<bool>,
}

/// The names of the DNS choices, by their ids.
fn services() -> Vec<(&'static str, &'static str)> {
    let mut list = vec![("auto", "Automatic")];
    list.extend(nmconf::SERVICES.iter().map(|s| (s.0, s.1)));
    list.push(("custom", "Custom"));
    list
}

impl Net {
    pub fn new(root: &gtk::Widget, body: &gtk::Box) -> Rc<Self> {
        body.append(&ui::heading("Connection"));
        let main = ui::card();
        body.append(&main);
        let others_head = ui::heading("Other connections");
        let others = ui::card();
        others_head.set_visible(false);
        others.set_visible(false);
        body.append(&others_head);
        body.append(&others);
        Rc::new(Self { root: root.downgrade(), main, others_head, others, lines: RefCell::default(), shape: RefCell::default(), custom: Cell::new(false), typing: Cell::new(false) })
    }

    pub async fn load(self: &Rc<Self>, conn: &zbus::Connection) {
        let lines = nmconf::read(conn).await;
        self.render(lines);
    }

    fn refresh(self: &Rc<Self>) {
        let net = self.clone();
        glib::spawn_future_local(async move {
            if let Ok(conn) = kit::pk::system().await {
                net.load(&conn).await;
            }
        });
    }

    /// The connection stored at `path`.
    pub fn line(&self, path: &str) -> Option<Line> {
        self.lines.borrow().list.iter().find(|l| l.path == path).cloned()
    }

    /// Whether the computer is online through a Wi-Fi network, whose details are shown here then.
    pub fn on_wifi(&self) -> bool {
        self.lines.borrow().main().is_some_and(|l| l.kind == Kind::Wifi)
    }

    /// Whether NetworkManager was there to ask.
    pub fn running(&self) -> bool {
        self.lines.borrow().running
    }

    fn again(self: &Rc<Self>) {
        self.shape.borrow_mut().clear();
        let lines = self.lines.borrow().clone();
        self.render(lines);
    }

    fn render(self: &Rc<Self>, lines: Lines) {
        let shape = format!("{lines:?}");
        *self.lines.borrow_mut() = lines.clone();
        if self.typing.get() || *self.shape.borrow() == shape {
            return;
        }
        *self.shape.borrow_mut() = shape;
        ui::clear(&self.main);
        match lines.main() {
            Some(line) => self.draw_main(line, lines.encrypts),
            None if !lines.running => self.main.append(&ui::row(Some("signal_wifi_bad"), "NetworkManager isn't running", "Digit shows and changes connections through it").0),
            None => self.main.append(&ui::row(Some("signal_wifi_bad"), "Not connected", "Plug in a cable or join a Wi-Fi network").0),
        }
        let main = lines.main().map(|l| l.path.clone());
        let others: Vec<&Line> = lines.list.iter().filter(|l| l.kind != Kind::Wifi && Some(&l.path) != main.as_ref()).collect();
        self.others_head.set_visible(!others.is_empty());
        self.others.set_visible(!others.is_empty());
        ui::clear(&self.others);
        for line in others {
            self.draw_other(line);
        }
    }

    fn draw_main(self: &Rc<Self>, line: &Line, encrypts: bool) {
        let mut meta = vec![if line.up { "Connected" } else { "Connecting…" }.to_string()];
        if line.speed > 0 {
            meta.push(speed(line.speed));
        }
        meta.push(line.interface.clone());
        let (row, end) = ui::row(Some(line.kind.glyph()), &line.name, &meta.join(" · "));
        let more = ui::button("Settings…", "");
        self.opens(&more, &line.path);
        end.append(&more);
        self.main.append(&row);
        let now = nmconf::service(&line.setup.dns);
        // Servers are typed for "Custom"; until then nothing changes.
        let shown = if self.custom.get() { "custom" } else { now };
        let given = line.facts.dns.join(", ");
        let sub = match shown {
            "auto" if !given.is_empty() && line.setup.v4.method != Method::Manual => format!("From the router: {given}"),
            "auto" if line.setup.v4.method == Method::Manual => "None set".into(),
            "auto" => "From the router".into(),
            "custom" => "Your own servers".into(),
            _ => line.setup.dns.iter().filter(|d| !d.contains(':')).cloned().collect::<Vec<_>>().join(", "),
        };
        let (row, end) = ui::row(Some("dns"), "DNS server", &sub);
        let all = services();
        let names: Vec<&str> = all.iter().map(|s| s.1).collect();
        let pick = ui::dropdown(&names, all.iter().position(|s| s.0 == shown).unwrap_or(0) as u32);
        let (weak, was) = (Rc::downgrade(self), line.clone());
        pick.connect_selected_notify(move |p| {
            let Some(net) = weak.upgrade() else { return };
            let id = services().get(p.selected() as usize).map_or("auto", |s| s.0);
            net.custom.set(id == "custom");
            if id == "custom" {
                let weak = Rc::downgrade(&net);
                glib::idle_add_local_once(move || {
                    if let Some(net) = weak.upgrade() {
                        net.again();
                    }
                });
                return;
            }
            net.apply(&was, Setup { dns: nmconf::service_servers(id).unwrap_or_default(), ..was.setup.clone() });
        });
        end.append(&pick);
        self.main.append(&row);
        if shown == "custom" {
            let (row, end) = ui::row(None, "DNS servers", "With commas between them");
            let entry = gtk::Entry::new();
            entry.set_text(&if now == "custom" { line.setup.dns.join(", ") } else { String::new() });
            entry.set_placeholder_text(Some("1.1.1.1, 9.9.9.9"));
            entry.set_valign(gtk::Align::Center);
            entry.set_width_chars(26);
            entry.set_max_length(400);
            let (weak, was) = (Rc::downgrade(self), line.clone());
            let check = |text: &str| nmconf::parse_servers(text).and_then(|s| if s.is_empty() { Err("Type at least one address".into()) } else { Ok(()) });
            // With Enter or on leaving it, not while typing: half an address may be one too.
            let commit = {
                let entry = entry.downgrade();
                move || {
                    let (Some(entry), Some(net)) = (entry.upgrade(), weak.upgrade()) else { return };
                    net.typing.set(false);
                    let text = entry.text();
                    let wrong = check(&text).err();
                    entry.set_tooltip_text(wrong.as_deref());
                    if wrong.is_some() && !text.is_empty() { entry.add_css_class("error") } else { entry.remove_css_class("error") }
                    if let (None, Ok(dns)) = (wrong, nmconf::parse_servers(&text)) && dns != was.setup.dns {
                        net.custom.set(false);
                        net.apply(&was, Setup { dns, ..was.setup.clone() });
                    }
                }
            };
            let weak = Rc::downgrade(self);
            entry.connect_changed(move |e| {
                if let Some(net) = weak.upgrade() {
                    net.typing.set(true);
                }
                e.remove_css_class("error");
            });
            let done = commit.clone();
            entry.connect_activate(move |_| done());
            let focus = gtk::EventControllerFocus::new();
            focus.connect_leave(move |_| commit());
            entry.add_controller(focus);
            end.append(&entry);
            self.main.append(&row);
            if self.custom.get() && now != "custom" {
                entry.grab_focus();
            }
        }
        if encrypts {
            let (row, end) = ui::row(Some("lock"), "Encrypted DNS", "Others can't see which sites you look up");
            let names = Encrypted::ALL.map(|e| e.1);
            let pick = ui::dropdown(&names, Encrypted::ALL.iter().position(|e| e.0 == line.setup.encrypted).unwrap_or(0) as u32);
            let (weak, was) = (Rc::downgrade(self), line.clone());
            pick.connect_selected_notify(move |p| {
                if let Some(net) = weak.upgrade() {
                    net.apply(&was, Setup { encrypted: Encrypted::ALL[(p.selected() as usize).min(3)].0, ..was.setup.clone() });
                }
            });
            end.append(&pick);
            self.main.append(&row);
        }
        let f = &line.facts;
        let dns = if now == "auto" { String::new() } else { f.dns.join(", ") };
        for (label, value) in [("IP address", &f.address), ("Router", &f.gateway), ("DNS in use", &dns), ("IPv6", &f.ipv6), ("Hardware address", &f.mac)] {
            if !value.is_empty() {
                self.main.append(&fact(label, value));
            }
        }
    }

    fn draw_other(self: &Rc<Self>, line: &Line) {
        let state = match (line.up, line.active.is_some()) {
            (true, _) if !line.interface.is_empty() => format!("Connected · {}", line.interface),
            (true, _) => "Connected".into(),
            (_, true) => "Connecting…".into(),
            _ => "Not connected".into(),
        };
        let (row, end) = ui::row(Some(line.kind.glyph()), &line.name, &state);
        let more = kit::app::control("settings", "on-hover");
        more.set_tooltip_text(Some("Settings"));
        self.opens(&more, &line.path);
        end.append(&more);
        let switch = ui::Switch::new();
        switch.set_valign(gtk::Align::Center);
        switch.set_active(line.active.is_some());
        let (weak, line) = (Rc::downgrade(self), line.clone());
        switch.connect_active_notify(move |s| {
            let (on, weak, line) = (s.is_active(), weak.clone(), line.clone());
            glib::spawn_future_local(async move {
                let result = match kit::pk::system().await {
                    Ok(conn) if on => nmconf::connect(&conn, &line).await,
                    Ok(conn) => nmconf::disconnect(&conn, &line).await,
                    Err(e) => Err(e),
                };
                if let Err(e) = result {
                    ui::fail(&e);
                }
                // The switch shows how it really went.
                if let Some(net) = weak.upgrade() {
                    net.shape.borrow_mut().clear();
                    net.refresh();
                }
            });
        });
        end.append(&switch);
        self.others.append(&row);
    }

    /// `button` opens the settings of the connection stored at `path`.
    pub fn opens(self: &Rc<Self>, button: &gtk::Button, path: &str) {
        let (weak, path) = (Rc::downgrade(self), path.to_string());
        button.connect_clicked(move |b| {
            if let Some(net) = weak.upgrade() && let Some(line) = net.line(&path) {
                let encrypts = net.lines.borrow().encrypts;
                sheet(&net, ui::root(b), line, encrypts);
            }
        });
    }

    fn apply(self: &Rc<Self>, line: &Line, to: Setup) {
        if to == line.setup {
            return;
        }
        ui::busy(&format!("Changing {}…", line.name), None);
        let (weak, line): (Weak<Self>, Line) = (Rc::downgrade(self), line.clone());
        glib::spawn_future_local(async move {
            let result = match kit::pk::system().await {
                Ok(conn) => nmconf::save(&conn, &line, &to).await,
                Err(e) => Err(e),
            };
            match result {
                Ok(()) => ui::done(&format!("{} changed", line.name)),
                Err(e) => ui::fail(&format!("Couldn't change {}: {e}", line.name)),
            }
            // What is really set shows again, also after a failure.
            if let Some(net) = weak.upgrade().filter(|n| n.root.upgrade().is_some()) {
                net.shape.borrow_mut().clear();
                net.refresh();
            }
        });
    }
}

fn speed(mbps: u32) -> String {
    if mbps >= 1000 && mbps.is_multiple_of(100) { format!("{} Gb/s", mbps as f64 / 1000.0) } else { format!("{mbps} Mb/s") }
}

/// A row that tells something, which can be copied.
pub fn fact(label: &str, value: &str) -> gtk::Box {
    let (row, end) = ui::row(None, label, "");
    let v = ui::text(value, "dim");
    v.set_selectable(true);
    end.append(&v);
    row
}

fn field(card: &gtk::Box, title: &str, sub: &str, text: &str, hint: &str) -> gtk::Entry {
    let (row, end) = ui::row(None, title, sub);
    let entry = gtk::Entry::new();
    entry.set_text(text);
    entry.set_placeholder_text(Some(hint));
    entry.set_valign(gtk::Align::Center);
    entry.set_width_chars(24);
    entry.set_max_length(400);
    end.append(&entry);
    card.append(&row);
    entry
}

fn pick(card: &gtk::Box, title: &str, sub: &str, names: &[&str], at: usize) -> gtk::DropDown {
    let (row, end) = ui::row(None, title, sub);
    let pick = ui::dropdown(names, at as u32);
    end.append(&pick);
    card.append(&row);
    pick
}

/// `target`'s row takes changes only while `pick` is on one of `on`.
fn only_when(pick: &gtk::DropDown, target: &gtk::Entry, on: impl Fn(u32) -> bool + 'static) {
    let target = target.downgrade();
    let follow = move |p: &gtk::DropDown| {
        if let Some(row) = target.upgrade().and_then(|t| t.parent()).and_then(|end| end.parent()) {
            row.set_sensitive(on(p.selected()));
        }
    };
    follow(pick);
    pick.connect_selected_notify(follow);
}

/// The rows for one kind of address.
struct Addresses {
    six: bool,
    was: Ip,
    method: gtk::DropDown,
    address: gtk::Entry,
    gateway: gtk::Entry,
}

const METHODS: [Method; 3] = [Method::Auto, Method::Manual, Method::Off];

impl Addresses {
    fn new(list: &gtk::Box, line: &Line, six: bool) -> Self {
        let was = if six { line.setup.v6.clone() } else { line.setup.v4.clone() };
        let name = if six { "IPv6" } else { "IPv4" };
        list.append(&ui::heading(name));
        let card = ui::card();
        list.append(&card);
        let other = was.method == Method::Other;
        let names: &[&str] = if other { &["Set up elsewhere"] } else { &["Automatic", "Manual", "Off"] };
        let method = pick(&card, "Address", "Automatic takes the one the router gives", names, METHODS.iter().position(|m| *m == was.method).unwrap_or(0));
        method.set_sensitive(!other);
        // Going manual starts from the address it has now.
        let now = if six { String::new() } else { line.facts.address.clone() };
        let or = |own: &str, now: &str| if own.is_empty() { now.to_string() } else { own.to_string() };
        let address = field(&card, "IP address", "With its prefix length", &or(&was.address, &now), if six { "fd00::20/64" } else { "192.168.1.20/24" });
        let gateway = field(&card, "Router", "", &or(&was.gateway, if six { "" } else { &line.facts.gateway }), if six { "fd00::1" } else { "192.168.1.1" });
        for entry in [&address, &gateway] {
            only_when(&method, entry, move |at| !other && METHODS.get(at as usize) == Some(&Method::Manual));
        }
        Self { six, was, method, address, gateway }
    }

    fn read(&self) -> Result<Ip, (gtk::Entry, String)> {
        if self.was.method == Method::Other {
            return Ok(self.was.clone());
        }
        let method = METHODS.get(self.method.selected() as usize).copied().unwrap_or_default();
        if method != Method::Manual {
            // Nothing typed counts then, and what's stored with it stays.
            return Ok(if method == self.was.method { self.was.clone() } else { Ip { method, ..Ip::default() } });
        }
        let address = nmconf::parse_address(&self.address.text(), self.six).map_err(|e| (self.address.clone(), e))?;
        let gateway = nmconf::parse_gateway(&self.gateway.text(), self.six).map_err(|e| (self.gateway.clone(), e))?;
        Ok(Ip { method, address, gateway })
    }
}

/// Everything about one connection, changed all at once with Save.
fn sheet(net: &Rc<Net>, parent: Option<gtk::Window>, line: Line, encrypts: bool) {
    let content = ui::dialog_content(&line.name, "");
    content.set_size_request(560, -1);
    let list = gtk::Box::new(gtk::Orientation::Vertical, 0);
    let scroll = gtk::ScrolledWindow::new();
    scroll.set_hscrollbar_policy(gtk::PolicyType::Never);
    scroll.set_propagate_natural_height(true);
    scroll.set_max_content_height(540);
    scroll.set_child(Some(&list));
    content.append(&scroll);
    let was = line.setup.clone();

    let card = ui::card();
    list.append(&card);
    let (row, end) = ui::row(None, "Connect automatically", if line.kind == Kind::Vpn { "Together with the network" } else { "Whenever it's there" });
    let auto = ui::Switch::new();
    auto.set_active(was.autoconnect);
    auto.set_valign(gtk::Align::Center);
    end.append(&auto);
    card.append(&row);
    let metered = pick(&card, "Metered connection", "Apps that ask save data on it", &["Automatic", "Yes", "No"], match was.metered { None => 0, Some(true) => 1, Some(false) => 2 });

    list.append(&ui::heading("DNS"));
    let card = ui::card();
    list.append(&card);
    let all = services();
    let names: Vec<&str> = all.iter().map(|s| s.1).collect();
    let service = pick(&card, "DNS server", "Automatic uses the router's", &names, all.iter().position(|s| s.0 == nmconf::service(&was.dns)).unwrap_or(0));
    let servers = field(&card, "DNS servers", "With commas between them", &was.dns.join(", "), "1.1.1.1, 9.9.9.9");
    let last = all.len() as u32 - 1;
    only_when(&service, &servers, move |at| at == last);
    let typed = servers.downgrade();
    service.connect_selected_notify(move |p| {
        // The servers that come with a choice show, and are a start for one's own.
        if let (Some(entry), Some(dns)) = (typed.upgrade(), services().get(p.selected() as usize).filter(|s| s.0 != "custom").map(|s| nmconf::service_servers(s.0).unwrap_or_default())) {
            entry.set_text(&dns.join(", "));
        }
    });
    let search = field(&card, "Search domains", "Added to names without a dot", &was.search.join(", "), "home.lan");
    let encrypted = encrypts.then(|| pick(&card, "Encrypted DNS", "Always needs a server that can", &Encrypted::ALL.map(|e| e.1), Encrypted::ALL.iter().position(|e| e.0 == was.encrypted).unwrap_or(0)));

    let v4 = Addresses::new(&list, &line, false);
    let v6 = Addresses::new(&list, &line, true);

    let device = (line.kind != Kind::Vpn).then(|| {
        list.append(&ui::heading("Device"));
        let card = ui::card();
        list.append(&card);
        let mut macs = vec![(Mac::Default, "System default"), (Mac::Own, "The device's own"), (Mac::Stable, "Private, always the same"), (Mac::Random, "New each time")];
        if let Mac::Fixed(_) = &was.mac {
            macs.push((was.mac.clone(), "Set up elsewhere"));
        }
        let names: Vec<&str> = macs.iter().map(|m| m.1).collect();
        let mac = pick(&card, "Hardware address", "What the network sees of this computer", &names, macs.iter().position(|m| m.0 == was.mac).unwrap_or(0));
        let mtu = field(&card, "Packet size", "The MTU, in bytes. Empty for automatic", &if was.mtu > 0 { was.mtu.to_string() } else { String::new() }, "Automatic");
        (macs, mac, mtu)
    });

    let wrong = ui::text("", "sub");
    wrong.add_css_class("warn");
    wrong.set_visible(false);
    content.append(&wrong);
    let (cancel, save) = ui::dialog_buttons(&content, "Cancel", "Save", "accent");
    let dialog = ui::present_dialog(parent, &content, cancel.upcast_ref(), || {});
    let close = dialog.clone();
    cancel.connect_clicked(move |_| close.close());

    let read = move || -> Result<Setup, (gtk::Entry, String)> {
        let chosen = services().get(service.selected() as usize).map_or("auto", |s| s.0);
        let dns = match nmconf::service_servers(chosen) {
            Some(dns) => dns,
            None if chosen == "auto" => Vec::new(),
            None => nmconf::parse_servers(&servers.text()).and_then(|s| if s.is_empty() { Err("Type at least one DNS server".into()) } else { Ok(s) }).map_err(|e| (servers.clone(), e))?,
        };
        let mut to = Setup {
            autoconnect: auto.is_active(),
            metered: [None, Some(true), Some(false)][(metered.selected() as usize).min(2)],
            // The same service in another order is no change.
            dns: if chosen == nmconf::service(&was.dns) && chosen != "custom" { was.dns.clone() } else { dns },
            search: nmconf::parse_domains(&search.text()).map_err(|e| (search.clone(), e))?,
            encrypted: encrypted.as_ref().map_or(was.encrypted, |e| Encrypted::ALL[(e.selected() as usize).min(3)].0),
            v4: v4.read()?,
            v6: v6.read()?,
            ..was.clone()
        };
        // The router tells its DNS only along with an address, so names would stop working.
        if to.dns.is_empty() && to.v4 != was.v4 && to.v4.method == Method::Manual && !to.v4.gateway.is_empty() {
            return Err((servers.clone(), "Choose a DNS server too, the router gives none with a manual address".into()));
        }
        if let Some((macs, mac, mtu)) = &device {
            to.mac = macs.get(mac.selected() as usize).map(|m| m.0.clone()).unwrap_or_default();
            to.mtu = match mtu.text().trim() {
                "" => 0,
                t => t.parse().ok().filter(|n| (576..=65535).contains(n)).ok_or_else(|| (mtu.clone(), "The packet size is between 576 and 65535".to_string()))?,
            };
        }
        Ok(to)
    };
    let weak = Rc::downgrade(net);
    let marked: RefCell<Option<gtk::Entry>> = RefCell::new(None);
    save.connect_clicked(move |_| {
        if let Some(entry) = marked.take() {
            entry.remove_css_class("error");
        }
        match read() {
            Ok(to) => {
                dialog.close();
                if let Some(net) = weak.upgrade() {
                    net.custom.set(false);
                    net.apply(&line, to);
                }
            }
            Err((entry, text)) => {
                entry.add_css_class("error");
                entry.grab_focus();
                marked.replace(Some(entry));
                wrong.set_text(&text);
                wrong.set_visible(true);
            }
        }
    });
}
