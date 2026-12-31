//! How each network connection is set up: its DNS servers, addresses and the rest that
//! NetworkManager keeps in a connection's profile. A change is written into the profile as it is
//! stored, so what isn't shown here (passwords, routes, a VPN's own settings) stays as it was,
//! and is applied to the connection while it's up. `nm` has the Wi-Fi networks and the link.

use crate::nm::{Details, NM, ROOT, SETTINGS, proxy, tidy};
use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use zbus::{ObjectPath, OwnedObjectPath, OwnedVariant as OwnedValue, Variant as Value};

/// A profile's settings as NetworkManager has them: groups of named values.
pub type Raw = HashMap<String, HashMap<String, OwnedValue>>;

const PROFILE: &str = "org.freedesktop.NetworkManager.Settings.Connection";
const DEVICE: &str = "org.freedesktop.NetworkManager.Device";
const ACTIVE: &str = "org.freedesktop.NetworkManager.Connection.Active";

/// DNS services to choose from: an id, the name and the addresses they give out.
pub const SERVICES: [(&str, &str, [&str; 4]); 4] = [
    ("cloudflare", "Cloudflare", ["1.1.1.1", "1.0.0.1", "2606:4700:4700::1111", "2606:4700:4700::1001"]),
    ("google", "Google", ["8.8.8.8", "8.8.4.4", "2001:4860:4860::8888", "2001:4860:4860::8844"]),
    ("quad9", "Quad9", ["9.9.9.9", "149.112.112.112", "2620:fe::fe", "2620:fe::9"]),
    ("adguard", "AdGuard", ["94.140.14.14", "94.140.15.15", "2a10:50c0::ad1:ff", "2a10:50c0::ad2:ff"]),
];

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Kind {
    #[default]
    Wired,
    Wifi,
    Vpn,
}

impl Kind {
    fn of(name: &str) -> Option<Self> {
        match name {
            "802-3-ethernet" => Some(Kind::Wired),
            "802-11-wireless" => Some(Kind::Wifi),
            "vpn" | "wireguard" => Some(Kind::Vpn),
            // Bridges, tunnels and the like belong to the programs that made them.
            _ => None,
        }
    }

    /// The group its device's settings are in.
    fn group(self) -> Option<&'static str> {
        match self {
            Kind::Wired => Some("802-3-ethernet"),
            Kind::Wifi => Some("802-11-wireless"),
            Kind::Vpn => None,
        }
    }

    pub fn glyph(self) -> &'static str {
        match self {
            Kind::Wired => "lan",
            Kind::Wifi => "wifi",
            Kind::Vpn => "vpn_key",
        }
    }
}

/// How a connection gets its addresses.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Method {
    /// From the router.
    #[default]
    Auto,
    Manual,
    Off,
    /// One set up elsewhere (shared with others, link-local only), which stays as it is.
    Other,
}

impl Method {
    fn of(name: &str) -> Self {
        match name {
            "auto" | "" => Method::Auto,
            "manual" => Method::Manual,
            "disabled" | "ignore" => Method::Off,
            _ => Method::Other,
        }
    }

    /// Whether DNS servers can go with it.
    fn resolves(self) -> bool {
        matches!(self, Method::Auto | Method::Manual)
    }
}

/// The addresses of one kind, IPv4 or IPv6.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Ip {
    pub method: Method,
    /// With its prefix ("192.168.1.20/24"), the first of them when it has more.
    pub address: String,
    pub gateway: String,
}

/// Whether DNS lookups are encrypted, which only systemd-resolved does.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Encrypted {
    /// As the system is set up.
    #[default]
    Default,
    Off,
    /// When the server can.
    Try,
    Always,
}

impl Encrypted {
    pub const ALL: [(Encrypted, &str); 4] = [(Encrypted::Default, "System default"), (Encrypted::Off, "Off"), (Encrypted::Try, "When possible"), (Encrypted::Always, "Always")];

    fn number(self) -> i32 {
        match self {
            Encrypted::Default => -1,
            Encrypted::Off => 0,
            Encrypted::Try => 1,
            Encrypted::Always => 2,
        }
    }
}

/// The hardware address the device shows to the network.
#[derive(Clone, Debug, Default, PartialEq)]
pub enum Mac {
    #[default]
    Default,
    Own,
    /// A made-up one that stays the same on this network.
    Stable,
    /// A new one each time.
    Random,
    /// One typed in elsewhere, which stays.
    Fixed(String),
}

impl Mac {
    fn of(text: &str) -> Self {
        match text {
            "" | "preserve" => Mac::Default,
            "permanent" => Mac::Own,
            "stable" | "stable-ssid" => Mac::Stable,
            "random" => Mac::Random,
            fixed => Mac::Fixed(fixed.into()),
        }
    }

    fn text(&self) -> &str {
        match self {
            Mac::Default => "",
            Mac::Own => "permanent",
            Mac::Stable => "stable",
            Mac::Random => "random",
            Mac::Fixed(text) => text,
        }
    }
}

/// What can be changed about a connection.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Setup {
    pub autoconnect: bool,
    /// None: NetworkManager's own guess.
    pub metered: Option<bool>,
    /// The DNS servers set for it, or none for those the router gives.
    pub dns: Vec<String>,
    pub search: Vec<String>,
    pub encrypted: Encrypted,
    pub v4: Ip,
    pub v6: Ip,
    pub mac: Mac,
    /// The largest packet in bytes; 0 for automatic.
    pub mtu: u32,
}

/// A connection: its profile, and how it is right now.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Line {
    pub path: String,
    pub name: String,
    pub kind: Kind,
    pub setup: Setup,
    /// The active connection it is, and its device, while it's up or on its way.
    pub active: Option<String>,
    pub device: Option<String>,
    pub interface: String,
    pub up: bool,
    /// The one the computer goes online through.
    pub primary: bool,
    /// In Mb/s, for a cable.
    pub speed: u32,
    pub facts: Details,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Lines {
    /// NetworkManager, which has them, is running.
    pub running: bool,
    pub list: Vec<Line>,
    /// DNS lookups can be encrypted here.
    pub encrypts: bool,
}

impl Lines {
    /// The one to show first: what the computer goes online through, or else is connected to.
    pub fn main(&self) -> Option<&Line> {
        let real = |l: &&Line| l.kind != Kind::Vpn;
        self.list.iter().filter(real).find(|l| l.primary).or_else(|| self.list.iter().filter(real).find(|l| l.up))
    }
}

fn string(v: Option<&OwnedValue>) -> String {
    v.and_then(|v| String::try_from(v.try_clone().ok()?).ok()).unwrap_or_default()
}

fn strings(v: Option<&OwnedValue>) -> Vec<String> {
    v.and_then(|v| Vec::<String>::try_from(v.try_clone().ok()?).ok()).unwrap_or_default()
}

fn flag(v: Option<&OwnedValue>) -> Option<bool> {
    v.and_then(|v| bool::try_from(v).ok())
}

fn int(v: Option<&OwnedValue>) -> Option<i32> {
    v.and_then(|v| i32::try_from(v).ok())
}

/// The servers of one kind, from the names they have today or the numbers they had before.
fn servers(group: Option<&HashMap<String, OwnedValue>>, six: bool) -> Vec<String> {
    let Some(group) = group else { return Vec::new() };
    let named = strings(group.get("dns-data"));
    if !named.is_empty() {
        return named;
    }
    let old = group.get("dns").and_then(|v| v.try_clone().ok());
    if six {
        old.and_then(|v| Vec::<Vec<u8>>::try_from(v).ok()).unwrap_or_default().into_iter().filter_map(|b| <[u8; 16]>::try_from(b).ok()).map(|b| Ipv6Addr::from(b).to_string()).collect()
    } else {
        // In network byte order, whatever the computer's.
        old.and_then(|v| Vec::<u32>::try_from(v).ok()).unwrap_or_default().into_iter().map(|n| Ipv4Addr::from(n.to_ne_bytes()).to_string()).collect()
    }
}

fn ip_of(group: Option<&HashMap<String, OwnedValue>>) -> Ip {
    let get = |key: &str| group.and_then(|g| g.get(key));
    let first = get("address-data").and_then(|v| Vec::<HashMap<String, OwnedValue>>::try_from(v.try_clone().ok()?).ok()).unwrap_or_default().into_iter().next();
    let address = first.map(|a| format!("{}/{}", string(a.get("address")), a.get("prefix").and_then(|v| u32::try_from(v).ok()).unwrap_or(0))).unwrap_or_default();
    Ip { method: Method::of(&string(get("method"))), address, gateway: string(get("gateway")) }
}

/// What `raw` says, for a connection of `kind`.
fn setup_of(raw: &Raw, kind: Kind) -> Setup {
    let base = raw.get("connection");
    let get = |key: &str| base.and_then(|c| c.get(key));
    let (v4, v6) = (raw.get("ipv4"), raw.get("ipv6"));
    let device = kind.group().and_then(|g| raw.get(g));
    let mut dns = servers(v4, false);
    dns.extend(servers(v6, true));
    let mut search = strings(v4.and_then(|g| g.get("dns-search")));
    for s in strings(v6.and_then(|g| g.get("dns-search"))) {
        if !search.contains(&s) {
            search.push(s);
        }
    }
    let mac = string(device.and_then(|d| d.get("assigned-mac-address")));
    Setup {
        autoconnect: flag(get("autoconnect")).unwrap_or(true),
        metered: match int(get("metered")) {
            Some(1) => Some(true),
            Some(2) => Some(false),
            _ => None,
        },
        dns,
        search,
        encrypted: match int(get("dns-over-tls")) {
            Some(0) => Encrypted::Off,
            Some(1) => Encrypted::Try,
            Some(2) => Encrypted::Always,
            _ => Encrypted::Default,
        },
        v4: ip_of(v4),
        v6: ip_of(v6),
        mac: Mac::of(&mac),
        mtu: device.and_then(|d| d.get("mtu")).and_then(|v| u32::try_from(v).ok()).unwrap_or(0),
    }
}

/// A server as typed: an address, which may have the name its certificate has after a "#".
fn server(text: &str) -> Option<IpAddr> {
    text.split_once('#').map_or(text, |(ip, _)| ip).parse().ok()
}

/// The servers in `text`, however they're separated.
pub fn parse_servers(text: &str) -> Result<Vec<String>, String> {
    let mut out: Vec<String> = Vec::new();
    for word in text.split([',', ';', ' ', '\n', '\t']).filter(|w| !w.is_empty()) {
        if server(word).is_none() {
            return Err(format!("{word} isn't an IP address"));
        }
        if !out.iter().any(|o| o == word) {
            out.push(word.to_string());
        }
    }
    Ok(out)
}

/// The domains in `text`.
pub fn parse_domains(text: &str) -> Result<Vec<String>, String> {
    let words: Vec<String> = text.split([',', ';', ' ']).filter(|w| !w.is_empty()).map(str::to_string).collect();
    match words.iter().find(|w| !w.trim_start_matches('~').chars().all(|c| c.is_alphanumeric() || matches!(c, '.' | '-' | '_')) || w.len() > 253) {
        Some(bad) => Err(format!("{bad} isn't a domain")),
        None => Ok(words),
    }
}

/// An address with its prefix; without one, that of a home network.
pub fn parse_address(text: &str, six: bool) -> Result<String, String> {
    let example = if six { "Type an address like fd00::20/64" } else { "Type an address like 192.168.1.20/24" };
    let (ip, prefix) = text.trim().split_once('/').unwrap_or((text.trim(), if six { "64" } else { "24" }));
    let (ip, prefix) = (ip.parse::<IpAddr>().map_err(|_| example)?, prefix.parse::<u8>().map_err(|_| example)?);
    if ip.is_ipv6() != six || prefix == 0 || prefix > if six { 128 } else { 32 } || ip.is_unspecified() || ip.is_multicast() {
        return Err(example.into());
    }
    Ok(format!("{ip}/{prefix}"))
}

/// A router's address, or nothing.
pub fn parse_gateway(text: &str, six: bool) -> Result<String, String> {
    match text.trim() {
        "" => Ok(String::new()),
        t => t.parse::<IpAddr>().ok().filter(|ip| ip.is_ipv6() == six && !ip.is_unspecified()).map(|ip| ip.to_string()).ok_or_else(|| format!("{t} isn't an IPv{} address", if six { 6 } else { 4 })),
    }
}

/// The service whose servers `dns` is: "auto" for none of its own, "custom" for others. Where
/// IPv6 is off, only the IPv4 ones are kept.
pub fn service(dns: &[String]) -> &'static str {
    if dns.is_empty() {
        return "auto";
    }
    let set: Vec<IpAddr> = dns.iter().filter_map(|d| server(d)).collect();
    let same = |all: Vec<IpAddr>| set.len() == all.len() && all.iter().all(|a| set.contains(a));
    let addresses = |s: &(&str, &str, [&str; 4])| s.2.iter().filter_map(|a| server(a)).collect::<Vec<_>>();
    SERVICES.iter().find(|s| same(addresses(s)) || same(addresses(s).into_iter().filter(IpAddr::is_ipv4).collect())).map_or("custom", |s| s.0)
}

/// The servers of the service `id`.
pub fn service_servers(id: &str) -> Option<Vec<String>> {
    SERVICES.iter().find(|s| s.0 == id).map(|s| s.2.iter().map(|a| a.to_string()).collect())
}

/// Writes what differs between `was` and `to` into `raw`. `named`: NetworkManager takes DNS
/// servers by their text, as it does since 1.42.
fn write(raw: Raw, kind: Kind, was: &Setup, to: &Setup, named: bool) -> Result<HashMap<String, HashMap<String, Value<'static>>>, String> {
    let mut all: HashMap<String, HashMap<String, Value<'static>>> = raw.into_iter().map(|(g, m)| (g, m.into_iter().map(|(k, v)| (k, Value::from(v))).collect())).collect();
    fn put(group: &mut HashMap<String, Value<'static>>, key: &str, value: Option<Value<'static>>) {
        match value {
            Some(v) => group.insert(key.into(), v),
            None => group.remove(key),
        };
    }
    {
        let base = all.entry("connection".into()).or_default();
        if was.autoconnect != to.autoconnect {
            put(base, "autoconnect", Some(Value::from(to.autoconnect)));
        }
        if was.metered != to.metered {
            put(base, "metered", to.metered.map(|on| Value::from(if on { 1i32 } else { 2 })));
        }
        if was.encrypted != to.encrypted {
            put(base, "dns-over-tls", (to.encrypted != Encrypted::Default).then(|| Value::from(to.encrypted.number())));
        }
    }
    if let Some(name) = kind.group() {
        let group = all.entry(name.into()).or_default();
        if was.mac != to.mac {
            // The old name for it would win over the new one.
            group.remove("cloned-mac-address");
            put(group, "assigned-mac-address", (to.mac != Mac::Default).then(|| Value::from(to.mac.text().to_string())));
        }
        if was.mtu != to.mtu {
            put(group, "mtu", (to.mtu > 0).then(|| Value::from(to.mtu)));
        }
    }
    for (name, six, old, new) in [("ipv4", false, &was.v4, &to.v4), ("ipv6", true, &was.v6, &to.v6)] {
        let group = all.entry(name.into()).or_default();
        // The numbers of old are there beside the text, and would win over what's changed.
        for (legacy, today) in [("addresses", "address-data"), ("routes", "route-data"), ("dns", "dns-data")] {
            if group.contains_key(today) {
                group.remove(legacy);
            }
        }
        if old != new {
            put(group, "method", Some(Value::from(match new.method {
                Method::Auto => "auto",
                Method::Manual => "manual",
                Method::Off => "disabled",
                Method::Other => return Err("This connection is set up elsewhere".into()),
            })));
            group.remove("addresses");
            if new.method == Method::Manual {
                let (ip, prefix) = new.address.split_once('/').ok_or("The address is missing")?;
                let first: HashMap<String, Value> = [("address".to_string(), Value::from(ip.to_string())), ("prefix".to_string(), Value::from(prefix.parse::<u32>().map_err(|e| e.to_string())?))].into();
                // Only the first of several addresses shows, and only it changes.
                let mut list = vec![first];
                if old.method == Method::Manual && let Some(more) = group.get("address-data").and_then(|v| v.try_clone().ok()).and_then(|v| Vec::<HashMap<String, Value>>::try_from(v).ok()) {
                    list.extend(more.into_iter().skip(1));
                }
                put(group, "address-data", Some(Value::from(list)));
                put(group, "gateway", (!new.gateway.is_empty()).then(|| Value::from(new.gateway.clone())));
            } else {
                group.remove("address-data");
                group.remove("gateway");
            }
        }
        if was.dns != to.dns || was.search != to.search || old.method != new.method {
            let mine: Vec<String> = to.dns.iter().filter(|d| server(d).is_some_and(|ip| ip.is_ipv6() == six)).cloned().collect();
            group.remove("dns");
            group.remove("dns-data");
            let takes = new.method.resolves();
            if takes && !mine.is_empty() {
                if named {
                    put(group, "dns-data", Some(Value::from(mine)));
                } else if six {
                    put(group, "dns", Some(Value::from(mine.iter().filter_map(|d| server(d)).filter_map(|ip| if let IpAddr::V6(ip) = ip { Some(ip.octets().to_vec()) } else { None }).collect::<Vec<Vec<u8>>>())));
                } else {
                    put(group, "dns", Some(Value::from(mine.iter().filter_map(|d| server(d)).filter_map(|ip| if let IpAddr::V4(ip) = ip { Some(u32::from_ne_bytes(ip.octets())) } else { None }).collect::<Vec<u32>>())));
                }
            }
            // Servers of its own replace the router's, of both kinds; none give way to them.
            if was.dns != to.dns {
                put(group, "ignore-auto-dns", (!to.dns.is_empty()).then(|| Value::from(true)));
            }
            put(group, "dns-search", (takes && !to.search.is_empty()).then(|| Value::from(to.search.clone())));
        }
    }
    Ok(all)
}

/// Every wired, Wi-Fi and VPN connection there is, those that are up first.
pub async fn read(conn: &zbus::Connection) -> Lines {
    let mut out = Lines::default();
    if let Ok(dns) = proxy(conn, "/org/freedesktop/NetworkManager/DnsManager", "org.freedesktop.NetworkManager.DnsManager").await {
        out.encrypts = dns.get_property::<String>("Mode").await.is_ok_and(|m| m == "systemd-resolved");
    }
    let (Ok(root), Ok(settings)) = (proxy(conn, ROOT, NM).await, proxy(conn, SETTINGS, "org.freedesktop.NetworkManager.Settings").await) else { return out };
    for path in settings.call::<_, _, Vec<OwnedObjectPath>>("ListConnections", &()).await.unwrap_or_default() {
        let Ok(profile) = proxy(conn, path.as_str(), PROFILE).await else { continue };
        let Ok(raw) = profile.call::<_, _, Raw>("GetSettings", &()).await else { continue };
        let base = raw.get("connection");
        let Some(kind) = Kind::of(&string(base.and_then(|c| c.get("type")))) else { continue };
        out.list.push(Line { path: path.to_string(), name: string(base.and_then(|c| c.get("id"))), kind, setup: setup_of(&raw, kind), ..Line::default() });
    }
    out.running = root.get_property::<u32>("State").await.is_ok();
    let primary = root.get_property::<OwnedObjectPath>("PrimaryConnection").await.map(|p| p.to_string()).unwrap_or_default();
    for path in root.get_property::<Vec<OwnedObjectPath>>("ActiveConnections").await.unwrap_or_default() {
        let Ok(active) = proxy(conn, path.as_str(), ACTIVE).await else { continue };
        let of = active.get_property::<OwnedObjectPath>("Connection").await.map(|p| p.to_string()).unwrap_or_default();
        let Some(line) = out.list.iter_mut().find(|l| l.path == of) else { continue };
        line.active = Some(path.to_string());
        line.up = active.get_property::<u32>("State").await.unwrap_or(0) == 2;
        line.primary = path.as_str() == primary;
        let device = active.get_property::<Vec<OwnedObjectPath>>("Devices").await.unwrap_or_default().into_iter().next();
        let Some(device) = device else { continue };
        line.device = Some(device.to_string());
        let Ok(dev) = proxy(conn, device.as_str(), DEVICE).await else { continue };
        line.interface = dev.get_property::<String>("Interface").await.unwrap_or_default();
        line.facts.mac = dev.get_property::<String>("HwAddress").await.unwrap_or_default();
        crate::nm::ip(conn, &dev, &mut line.facts).await;
        if line.kind == Kind::Wired && let Ok(wired) = proxy(conn, device.as_str(), "org.freedesktop.NetworkManager.Device.Wired").await {
            line.speed = wired.get_property::<u32>("Speed").await.unwrap_or(0);
        }
    }
    out.list.sort_by(|a, b| (b.primary, b.up).cmp(&(a.primary, a.up)).then(a.name.to_lowercase().cmp(&b.name.to_lowercase())));
    out
}

/// Whether NetworkManager `version` takes DNS servers as text.
fn takes_names(version: &str) -> bool {
    let mut parts = version.split('.').map(|p| p.parse::<u32>().unwrap_or(0));
    (parts.next().unwrap_or(0), parts.next().unwrap_or(0)) >= (1, 42)
}

/// Changes the connection `line` to `to`, and puts it to use at once when it's up. What another
/// program changed since `line` was read stays.
pub async fn save(conn: &zbus::Connection, line: &Line, to: &Setup) -> Result<(), String> {
    if *to == line.setup {
        return Ok(());
    }
    let version = proxy(conn, ROOT, NM).await?.get_property::<String>("Version").await.unwrap_or_default();
    let profile = proxy(conn, &line.path, PROFILE).await?;
    let raw: Raw = profile.call("GetSettings", &()).await.map_err(tidy)?;
    let next = write(raw, line.kind, &line.setup, to, takes_names(&version))?;
    // The passwords aren't in what it gave, and it keeps those it has when none come back.
    let ask = zbus::proxy::MethodFlags::ALLOW_INTERACTIVE_AUTH;
    profile.call_with_flags::<_, _, ()>("Update", ask, &(next,)).await.map_err(tidy)?;
    let (Some(device), true) = (&line.device, line.active.is_some()) else { return Ok(()) };
    // Only for when it connects.
    if (Setup { autoconnect: line.setup.autoconnect, ..to.clone() }) == line.setup {
        return Ok(());
    }
    if line.kind != Kind::Vpn {
        let dev = proxy(conn, device, DEVICE).await?;
        let as_stored: HashMap<String, HashMap<String, Value>> = HashMap::new();
        if dev.call_with_flags::<_, _, ()>("Reapply", ask, &(as_stored, 0u64, 0u32)).await.is_ok() {
            return Ok(());
        }
    }
    // Some of it, such as the hardware address, only a new connection takes.
    connect(conn, line).await
}

/// Connects `line`.
pub async fn connect(conn: &zbus::Connection, line: &Line) -> Result<(), String> {
    let none = ObjectPath::try_from("/").map_err(|e| e.to_string())?;
    let profile = ObjectPath::try_from(line.path.as_str()).map_err(|e| e.to_string())?;
    let device = match &line.device {
        Some(d) if line.kind != Kind::Vpn => ObjectPath::try_from(d.as_str()).map_err(|e| e.to_string())?,
        _ => none.clone(),
    };
    let active: OwnedObjectPath = proxy(conn, ROOT, NM).await?.call("ActivateConnection", &(profile, device, none)).await.map_err(tidy)?;
    for _ in 0..60 {
        gtk::glib::timeout_future(std::time::Duration::from_millis(500)).await;
        let state = match proxy(conn, active.as_str(), ACTIVE).await {
            Ok(a) => a.get_property::<u32>("State").await.unwrap_or(4),
            Err(_) => 4,
        };
        match state {
            0 | 1 => {}
            2 => return Ok(()),
            _ => break,
        }
    }
    Err(format!("Couldn't connect to {}", line.name))
}

/// Disconnects `line`.
pub async fn disconnect(conn: &zbus::Connection, line: &Line) -> Result<(), String> {
    let Some(active) = &line.active else { return Ok(()) };
    let active = ObjectPath::try_from(active.as_str()).map_err(|e| e.to_string())?;
    proxy(conn, ROOT, NM).await?.call_method("DeactivateConnection", &(active,)).await.map(|_| ()).map_err(tidy)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn own(v: Value<'static>) -> OwnedValue {
        v.try_to_owned().unwrap()
    }

    fn address(ip: &str, prefix: u32) -> HashMap<String, Value<'static>> {
        [("address".to_string(), Value::from(ip.to_string())), ("prefix".to_string(), Value::from(prefix))].into()
    }

    /// A wired connection as NetworkManager 1.58 gives it, with the old names beside the new.
    fn raw() -> Raw {
        let group = |list: Vec<(&str, Value<'static>)>| list.into_iter().map(|(k, v)| (k.to_string(), own(v))).collect::<HashMap<_, _>>();
        [
            ("connection".to_string(), group(vec![("id", Value::from("Wired connection 1")), ("type", Value::from("802-3-ethernet")), ("uuid", Value::from("u")), ("autoconnect-priority", Value::from(-999i32))])),
            ("802-3-ethernet".to_string(), group(vec![("auto-negotiate", Value::from(false)), ("cloned-mac-address", Value::from(vec![1u8, 2]))])),
            ("ipv4".to_string(), group(vec![("method", Value::from("auto")), ("dns", Value::from(vec![u32::from_ne_bytes([1, 1, 1, 1])])), ("dns-data", Value::from(vec!["1.1.1.1"])), ("ignore-auto-dns", Value::from(true)), ("routes", Value::from(Vec::<Vec<u32>>::new())), ("route-data", Value::from(vec![address("10.0.0.0", 8)])), ("addresses", Value::from(Vec::<Vec<u32>>::new())), ("address-data", Value::from(Vec::<HashMap<String, Value>>::new()))])),
            ("ipv6".to_string(), group(vec![("method", Value::from("auto"))])),
        ]
        .into()
    }

    /// `write`, read back as NetworkManager would give it.
    fn through(to: &Setup, named: bool) -> (Raw, Setup) {
        let was = setup_of(&raw(), Kind::Wired);
        let next: Raw = write(raw(), Kind::Wired, &was, to, named).unwrap().into_iter().map(|(g, m)| (g, m.into_iter().map(|(k, v)| (k, own(v))).collect())).collect();
        let read = setup_of(&next, Kind::Wired);
        (next, read)
    }

    #[test]
    fn a_profile_reads_as_it_is_set_up() {
        let s = setup_of(&raw(), Kind::Wired);
        assert!(s.autoconnect && s.metered.is_none() && s.encrypted == Encrypted::Default && s.mtu == 0);
        assert_eq!((s.dns.as_slice(), s.v4.method, s.v6.method), (&["1.1.1.1".to_string()][..], Method::Auto, Method::Auto));
        // From before there was text for them.
        let mut old = raw();
        old.get_mut("ipv4").unwrap().remove("dns-data");
        old.get_mut("ipv6").unwrap().insert("dns".into(), own(Value::from(vec!["2620:fe::fe".parse::<Ipv6Addr>().unwrap().octets().to_vec()])));
        assert_eq!(setup_of(&old, Kind::Wired).dns, ["1.1.1.1", "2620:fe::fe"]);
    }

    #[test]
    fn dns_servers_go_to_their_kind_and_replace_the_routers() {
        let was = setup_of(&raw(), Kind::Wired);
        let to = Setup { dns: service_servers("quad9").unwrap(), encrypted: Encrypted::Always, ..was.clone() };
        for named in [true, false] {
            let (next, read) = through(&to, named);
            assert_eq!(read, to);
            for group in ["ipv4", "ipv6"] {
                assert_eq!(flag(next[group].get("ignore-auto-dns")), Some(true));
                // Never both: the old one would win.
                assert_eq!((next[group].contains_key("dns-data"), next[group].contains_key("dns")), (named, !named));
            }
        }
        // Back to the router's.
        let (next, read) = through(&Setup { dns: Vec::new(), ..was }, true);
        assert!(read.dns.is_empty() && !next["ipv4"].contains_key("ignore-auto-dns") && !next["ipv4"].contains_key("dns"));
    }

    #[test]
    fn what_isnt_changed_stays_as_it_was() {
        let was = setup_of(&raw(), Kind::Wired);
        let (next, read) = through(&Setup { autoconnect: false, metered: Some(true), ..was.clone() }, true);
        assert_eq!((read.autoconnect, read.metered), (false, Some(true)));
        assert_eq!(int(next["connection"].get("autoconnect-priority")), Some(-999));
        assert!(next["802-3-ethernet"].contains_key("cloned-mac-address") && next["ipv4"].contains_key("route-data"));
        assert_eq!(read.dns, was.dns);
        assert_eq!(flag(next["ipv4"].get("ignore-auto-dns")), Some(true));
    }

    #[test]
    fn a_fixed_address_goes_in_and_out() {
        let was = setup_of(&raw(), Kind::Wired);
        let v4 = Ip { method: Method::Manual, address: "192.168.1.20/24".into(), gateway: "192.168.1.1".into() };
        let to = Setup { v4: v4.clone(), v6: Ip { method: Method::Off, ..Ip::default() }, mac: Mac::Random, mtu: 1400, ..was.clone() };
        let (next, read) = through(&to, true);
        assert_eq!(read, to);
        assert!(!next["ipv4"].contains_key("addresses") && !next["802-3-ethernet"].contains_key("cloned-mac-address"));
        // Turned off, IPv6 takes no servers of its own.
        let (next, _) = through(&Setup { dns: service_servers("google").unwrap(), ..to.clone() }, true);
        assert!(!next["ipv6"].contains_key("dns-data"));
        // Without an address there is nothing to set, and one from elsewhere isn't touched.
        for v4 in [Ip { address: String::new(), ..v4 }, Ip { method: Method::Other, ..Ip::default() }] {
            assert!(write(raw(), Kind::Wired, &was, &Setup { v4, ..was.clone() }, true).is_err());
        }
    }

    #[test]
    fn only_the_first_of_several_addresses_changes() {
        let mut raw = raw();
        let v4 = raw.get_mut("ipv4").unwrap();
        v4.insert("method".into(), own(Value::from("manual")));
        v4.insert("address-data".into(), own(Value::from(vec![address("10.0.0.2", 24), address("10.0.0.3", 24)])));
        let was = setup_of(&raw, Kind::Wired);
        assert_eq!(was.v4.address, "10.0.0.2/24");
        let to = Setup { v4: Ip { address: "10.0.0.9/24".into(), ..was.v4.clone() }, ..was.clone() };
        let next = write(raw, Kind::Wired, &was, &to, true).unwrap();
        let list = Vec::<HashMap<String, Value>>::try_from(next["ipv4"]["address-data"].try_clone().unwrap()).unwrap();
        assert_eq!(list, [address("10.0.0.9", 24), address("10.0.0.3", 24)]);
    }

    #[test]
    fn typed_addresses_are_checked() {
        assert_eq!(parse_servers("1.1.1.1, 2620:fe::fe  9.9.9.9#dns.quad9.net,1.1.1.1").unwrap(), ["1.1.1.1", "2620:fe::fe", "9.9.9.9#dns.quad9.net"]);
        assert!(parse_servers("1.1.1.300").is_err() && parse_servers("dns.google").is_err() && parse_servers(" ").unwrap().is_empty());
        assert_eq!(parse_address("192.168.1.20", false).unwrap(), "192.168.1.20/24");
        assert_eq!(parse_address("fd00::20/48", true).unwrap(), "fd00::20/48");
        for bad in ["", "192.168.1.20/33", "192.168.1.20/0", "fd00::20/64", "0.0.0.0/24", "192.168.1/24"] {
            assert!(parse_address(bad, false).is_err(), "{bad}");
        }
        assert_eq!(parse_gateway(" ", false).unwrap(), "");
        assert!(parse_gateway("fe80::1", true).is_ok() && parse_gateway("fe80::1", false).is_err());
        assert_eq!(parse_domains("home.lan, ~corp").unwrap(), ["home.lan", "~corp"]);
        assert!(parse_domains("a/b").is_err());
    }

    #[test]
    fn a_service_is_known_by_its_servers() {
        for (id, ..) in SERVICES {
            let mut dns = service_servers(id).unwrap();
            dns.reverse();
            assert_eq!(service(&dns), id);
        }
        assert_eq!((service(&[]), service(&["1.1.1.1".into()])), ("auto", "custom"));
        // As it reads back where IPv6 is off.
        assert_eq!(service(&["9.9.9.9".into(), "149.112.112.112".into()]), "quad9");
        assert!(takes_names("1.58.1") && takes_names("2.0") && !takes_names("1.40.18") && !takes_names(""));
    }
}
