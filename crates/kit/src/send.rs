use gtk::{gio, glib, prelude::*};
use serde_json::{Value, json};
use std::io::{Read, Write};
use std::net::{Ipv4Addr, UdpSocket};
use std::os::fd::FromRawFd;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

const GROUP: Ipv4Addr = Ipv4Addr::new(224, 0, 0, 167);
const PORT: u16 = 53317;

#[derive(Clone, PartialEq, Debug)]
pub enum Via {
    LocalSend { ip: String, port: u16, https: bool, fingerprint: String },
    KdeConnect { id: String },
}

#[derive(Clone, Debug)]
pub struct Peer {
    pub name: String,
    pub kind: String,
    pub via: Via,
}

impl Peer {
    pub fn icon(&self) -> &'static str {
        match self.kind.as_str() {
            "mobile" | "phone" | "smartphone" => "smartphone",
            "tablet" => "tablet",
            "web" => "language",
            _ => "computer",
        }
    }

    pub fn service(&self) -> &'static str {
        match self.via {
            Via::LocalSend { .. } => "LocalSend",
            Via::KdeConnect { .. } => "KDE Connect",
        }
    }
}

pub fn identity() -> String {
    let path = crate::theme::state_dir().join("localsend-id");
    if let Ok(id) = std::fs::read_to_string(&path) {
        if id.trim().len() >= 16 {
            return id.trim().to_string();
        }
    }
    let mut bytes = [0u8; 16];
    if let Ok(mut f) = std::fs::File::open("/dev/urandom") {
        let _ = std::io::Read::read_exact(&mut f, &mut bytes);
    }
    let id: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
    let _ = crate::atomic::write(&path, &id);
    id
}

fn alias() -> String {
    let host = std::fs::read_to_string("/etc/hostname").ok().map(|h| h.trim().to_string()).filter(|h| !h.is_empty());
    format!("digit · {}", host.unwrap_or_else(|| "linux".into()))
}

pub fn info(fingerprint: &str) -> Value {
    json!({
        "alias": alias(),
        "version": "2.1",
        "deviceModel": "Linux",
        "deviceType": "desktop",
        "fingerprint": fingerprint,
        "port": PORT,
        "protocol": "https",
        "download": false,
    })
}

fn bind() -> Option<UdpSocket> {
    // SAFETY: plain socket calls on a descriptor created here; every pointer is to a local of the size passed, and the descriptor is closed on failure or handed to UdpSocket, which then owns it.
    unsafe {
        let fd = libc::socket(libc::AF_INET, libc::SOCK_DGRAM | libc::SOCK_CLOEXEC, 0);
        if fd < 0 {
            return None;
        }
        let one: libc::c_int = 1;
        let len = std::mem::size_of::<libc::c_int>() as libc::socklen_t;
        libc::setsockopt(fd, libc::SOL_SOCKET, libc::SO_REUSEADDR, (&one as *const libc::c_int).cast(), len);
        libc::setsockopt(fd, libc::SOL_SOCKET, libc::SO_REUSEPORT, (&one as *const libc::c_int).cast(), len);
        let addr = libc::sockaddr_in { sin_family: libc::AF_INET as libc::sa_family_t, sin_port: PORT.to_be(), sin_addr: libc::in_addr { s_addr: 0 }, sin_zero: [0; 8] };
        if libc::bind(fd, (&addr as *const libc::sockaddr_in).cast(), std::mem::size_of::<libc::sockaddr_in>() as libc::socklen_t) < 0 {
            libc::close(fd);
            return None;
        }
        Some(UdpSocket::from_raw_fd(fd))
    }
}

pub fn discover() -> Vec<Peer> {
    let me = identity();
    let Some(sock) = bind() else { return Vec::new() };
    if sock.join_multicast_v4(&GROUP, &Ipv4Addr::UNSPECIFIED).is_err() {
        return Vec::new();
    }
    let _ = sock.set_read_timeout(Some(Duration::from_millis(250)));
    let mut hello = info(&me);
    hello["announce"] = json!(true);
    let hello = hello.to_string();
    let mut found: Vec<Peer> = Vec::new();
    let start = Instant::now();
    let mut buf = [0u8; 4096];
    let mut sent = 0;
    while start.elapsed() < Duration::from_millis(2600) {
        if sent < 3 && start.elapsed() >= Duration::from_millis(sent * 700) {
            let _ = sock.send_to(hello.as_bytes(), (GROUP, PORT));
            sent += 1;
        }
        let Ok((n, from)) = sock.recv_from(&mut buf) else { continue };
        let Ok(v) = serde_json::from_slice::<Value>(&buf[..n]) else { continue };
        if v.get("fingerprint").and_then(Value::as_str) == Some(me.as_str()) {
            continue;
        }
        let ip = from.ip().to_string();
        let port = v.get("port").and_then(Value::as_u64).unwrap_or(PORT as u64) as u16;
        let https = v.get("protocol").and_then(Value::as_str) != Some("http");
        let fingerprint = v.get("fingerprint").and_then(Value::as_str).unwrap_or_default().to_string();
        let via = Via::LocalSend { ip, port, https, fingerprint };
        if found.iter().any(|d| d.via == via) {
            continue;
        }
        found.push(Peer {
            name: v.get("alias").and_then(Value::as_str).unwrap_or("LocalSend").to_string(),
            kind: v.get("deviceType").and_then(Value::as_str).unwrap_or("desktop").to_string(),
            via,
        });
    }
    found
}

pub async fn kde() -> Vec<Peer> {
    let Ok(conn) = gio::bus_get_future(gio::BusType::Session).await else { return Vec::new() };
    let call = |path: String, iface: &str, method: &str, args: Option<glib::Variant>| {
        let conn = conn.clone();
        let iface = iface.to_string();
        let method = method.to_string();
        async move { conn.call_future(Some("org.kde.kdeconnect"), &path, &iface, &method, args.as_ref(), None, gio::DBusCallFlags::NONE, 3000).await.ok() }
    };
    let Some(ids) = call("/modules/kdeconnect".into(), "org.kde.kdeconnect.daemon", "devices", Some((true, true).to_variant())).await else { return Vec::new() };
    let ids: Vec<String> = ids.child_value(0).get().unwrap_or_default();
    let mut out = Vec::new();
    for id in ids {
        let path = format!("/modules/kdeconnect/devices/{id}");
        let prop = |name: &'static str| call(path.clone(), "org.freedesktop.DBus.Properties", "Get", Some(("org.kde.kdeconnect.device", name).to_variant()));
        let get = |v: Option<glib::Variant>| v.and_then(|v| v.child_value(0).as_variant()).and_then(|v| v.get::<String>());
        let name = get(prop("name").await).unwrap_or_else(|| id.clone());
        let kind = get(prop("type").await).unwrap_or_else(|| "phone".into());
        out.push(Peer { name, kind, via: Via::KdeConnect { id } });
    }
    out
}

pub async fn kde_send(id: &str, files: &[PathBuf]) -> bool {
    let Ok(conn) = gio::bus_get_future(gio::BusType::Session).await else { return false };
    let path = format!("/modules/kdeconnect/devices/{id}/share");
    for f in files {
        let uri = gio::File::for_path(f).uri().to_string();
        let r = conn.call_future(Some("org.kde.kdeconnect"), &path, "org.kde.kdeconnect.device.share", "shareUrl", Some(&(uri,).to_variant()), None, gio::DBusCallFlags::NONE, 10_000).await;
        if r.is_err() {
            return false;
        }
    }
    true
}

fn curl() -> Command {
    let mut c = Command::new("curl");
    c.args(["-sk", "--connect-timeout", "5", "--speed-limit", "1", "--speed-time", "30"]).stderr(Stdio::null());
    // SAFETY: the closure only calls prctl, which is async-signal-safe, between fork and exec.
    unsafe {
        c.pre_exec(|| {
            libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM);
            Ok(())
        });
    }
    c
}

fn mime(path: &Path) -> String {
    let (kind, _) = gio::content_type_guess(Some(path), None::<&[u8]>);
    gio::content_type_get_mime_type(&kind).map(|m| m.to_string()).unwrap_or_else(|| "application/octet-stream".into())
}

fn sha256(data: &[u8]) -> Vec<u8> {
    let mut sum = glib::Checksum::new(glib::ChecksumType::Sha256).expect("sha256");
    sum.update(data);
    sum.digest()
}

fn first_cert(said: &str) -> Option<Vec<u8>> {
    let (_, rest) = said.split_once("-----BEGIN CERTIFICATE-----")?;
    let (body, _) = rest.split_once("-----END CERTIFICATE-----")?;
    let body: String = body.chars().filter(|c| !c.is_whitespace()).collect();
    let der = glib::base64_decode(&body);
    (!der.is_empty()).then_some(der)
}

fn tlv(der: &[u8]) -> Option<(u8, usize, usize)> {
    let tag = *der.first()?;
    let first = *der.get(1)? as usize;
    let (len, head) = if first < 0x80 {
        (first, 2)
    } else {
        let n = first & 0x7f;
        if n == 0 || n > 4 {
            return None;
        }
        (der.get(2..2 + n)?.iter().fold(0usize, |len, b| len << 8 | *b as usize), 2 + n)
    };
    let total = head.checked_add(len)?;
    (total <= der.len()).then_some((tag, head, total))
}

fn inside(der: &[u8]) -> Option<&[u8]> {
    tlv(der).filter(|(tag, ..)| *tag == 0x30).map(|(_, head, total)| &der[head..total])
}

fn public_key(cert: &[u8]) -> Option<&[u8]> {
    let mut tbs = inside(inside(cert)?)?;
    if tbs.first() == Some(&0xa0) {
        tbs = &tbs[tlv(tbs)?.2..];
    }
    for _ in 0..5 {
        tbs = &tbs[tlv(tbs)?.2..];
    }
    let (tag, _, total) = tlv(tbs)?;
    (tag == 0x30).then(|| &tbs[..total])
}

fn pin_for(cert: &[u8], fingerprint: &str) -> Result<String, String> {
    let seen: String = sha256(cert).iter().map(|b| format!("{b:02X}")).collect();
    if fingerprint.trim().is_empty() || !seen.eq_ignore_ascii_case(fingerprint.trim()) {
        return Err("That device isn't the one it says it is".into());
    }
    let key = public_key(cert).ok_or("Bad certificate")?;
    Ok(format!("sha256//{}", glib::base64_encode(&sha256(key))))
}

fn pin(base: &str, fingerprint: &str) -> Result<String, String> {
    let out = curl().args(["--max-time", "20", "-o", "/dev/null", "-w", "%{certs}", &format!("{base}/info")]).output().map_err(|e| e.to_string())?;
    let cert = first_cert(&String::from_utf8_lossy(&out.stdout)).ok_or("Unreachable")?;
    pin_for(&cert, fingerprint)
}

/// Sends `files`, telling `progress` which one is on its way and how much of them all is through.
pub fn localsend(ip: &str, port: u16, https: bool, fingerprint: &str, files: &[PathBuf], progress: &dyn Fn(&str, f64)) -> Result<(), String> {
    let base = format!("{}://{ip}:{port}/api/localsend/v2", if https { "https" } else { "http" });
    let pin = if https { Some(pin(&base, fingerprint)?) } else { None };
    let curl = || {
        let mut c = curl();
        if let Some(pin) = &pin {
            c.args(["--pinnedpubkey", pin]);
        }
        c
    };
    let mut list = serde_json::Map::new();
    let mut sizes = Vec::new();
    for (i, f) in files.iter().enumerate() {
        let size = std::fs::metadata(f).map(|m| m.len()).map_err(|e| e.to_string())?;
        let name = f.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        sizes.push(size as f64);
        list.insert(format!("f{i}"), json!({ "id": format!("f{i}"), "fileName": name, "size": size, "fileType": mime(f) }));
    }
    let body = json!({ "info": info(&identity()), "files": list }).to_string();
    let mut child = curl()
        .args(["--max-time", "180", "-w", "\n%{http_code}", "-X", "POST", "-H", "Content-Type: application/json", "--data-binary", "@-", &format!("{base}/prepare-upload")])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .map_err(|e| e.to_string())?;
    if let Some(mut stdin) = child.stdin.take() {
        let _ = stdin.write_all(body.as_bytes());
    }
    let mut out = Vec::new();
    let result = child.stdout.take().ok_or("Bad reply")?.take(1024 * 1024 + 1).read_to_end(&mut out);
    if result.is_err() || out.len() > 1024 * 1024 {
        let _ = child.kill();
        let _ = child.wait();
        return Err("Bad reply".into());
    }
    let status = child.wait().map_err(|e| e.to_string())?;
    if !status.success() { return Err("Transfer failed".into()); }
    let text = String::from_utf8_lossy(&out).to_string();
    let (payload, code) = text.rsplit_once('\n').unwrap_or(("", text.as_str()));
    match code.trim() {
        "200" => {}
        "204" => return Ok(()),
        "403" => return Err("Declined".into()),
        "409" | "429" => return Err("Busy".into()),
        "" | "000" => return Err("Unreachable".into()),
        other => return Err(format!("Error {other}")),
    }
    let reply: Value = serde_json::from_str(payload).map_err(|_| "Bad reply".to_string())?;
    let session = reply.get("sessionId").and_then(Value::as_str).ok_or("Bad reply")?.to_string();
    let mut sent = 0;
    for (i, f) in files.iter().enumerate() {
        let id = format!("f{i}");
        let Some(token) = reply.get("files").and_then(|m| m.get(&id)).and_then(Value::as_str) else { continue };
        let name = f.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let total = sizes.iter().sum::<f64>().max(1.0);
        let (before, size) = (sizes[..i].iter().sum::<f64>(), sizes[i]);
        progress(&name, before / total);
        let url = format!("{base}/upload?sessionId={session}&fileId={id}&token={token}");
        let mut child = upload(curl(), f, &url).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().map_err(|e| e.to_string())?;
        if let Some(said) = child.stderr.take() {
            follow(said, |part| progress(&name, (before + size * part) / total));
        }
        let status = child.wait_with_output().map_err(|e| e.to_string())?;
        if !status.status.success() || String::from_utf8_lossy(&status.stdout).trim() != "200" {
            return Err("Transfer failed".into());
        }
        sent += 1;
    }
    send_result(sent, files.len())
}

// --data-binary buffers the whole file. Stream it with -T, keeping LocalSend's
// POST method and treating brackets and braces in the path literally.
fn upload(mut cmd: Command, file: &Path, url: &str) -> Command {
    cmd.args(["--no-silent", "--progress-bar", "--globoff", "-o", "/dev/null", "-w", "%{http_code}", "-X", "POST", "-H", "Content-Type: application/octet-stream", "-T"])
        .arg(file)
        .arg(url);
    cmd
}

/// Reads curl's progress bar to its end, telling `at` each time it moves.
fn follow(mut said: impl Read, mut at: impl FnMut(f64)) {
    let (mut line, mut buf, mut last) = (Vec::new(), [0u8; 1024], 0.0);
    while let Ok(n @ 1..) = said.read(&mut buf) {
        line.extend_from_slice(&buf[..n]);
        // The bar is drawn over itself; the newest one may still be coming in.
        if let Some(part) = line.rsplit(|b| *b == b'\r').find_map(percent).filter(|p| p - last >= 0.01) {
            last = part;
            at(part);
        }
        let start = line.iter().rposition(|b| *b == b'\r').unwrap_or(line.len().saturating_sub(1024));
        line.drain(..start);
    }
}

/// The part done in "#####   42.0%".
fn percent(bar: &[u8]) -> Option<f64> {
    let bar = std::str::from_utf8(bar).ok()?.trim_end().strip_suffix('%')?;
    let number = bar.rsplit(|c: char| !c.is_ascii_digit() && c != '.').next()?;
    number.parse::<f64>().ok().map(|p| (p / 100.0).clamp(0.0, 1.0))
}

fn send_result(sent: usize, total: usize) -> Result<(), String> {
    if sent == total { Ok(()) } else { Err(format!("Sent {sent} of {total}")) }
}

pub const APPS: &[(&str, &str)] = &[
    ("localsend", "LocalSend"),
    ("blip", "Blip"),
    ("warpinator", "Warpinator"),
    ("nozwock.packet", "Packet"),
    ("rquickshare", "RQuickShare"),
    ("quickshare", "Quick Share"),
    ("drey.warp", "Warp"),
    ("kdeconnect.handler", "KDE Connect"),
    ("kdeconnect-handler", "KDE Connect"),
    ("blueman-sendto", "Bluetooth"),
    ("bluetooth-sendto", "Bluetooth"),
    ("telegram", "Telegram"),
];

pub fn apps() -> Vec<(String, gio::AppInfo)> {
    let mut list: Vec<(String, gio::AppInfo)> = Vec::new();
    for info in gio::AppInfo::all() {
        let id = info.id().map(|i| i.to_lowercase()).unwrap_or_default();
        let Some((_, label)) = APPS.iter().find(|(k, _)| id.contains(k)) else { continue };
        if list.iter().any(|(n, _)| n == label) {
            continue;
        }
        list.push((label.to_string(), info));
    }
    list
}

pub fn launch_with(info: &gio::AppInfo, files: &[PathBuf], ctx: Option<&gio::AppLaunchContext>) -> Result<(), String> {
    let gfiles: Vec<gio::File> = files.iter().map(gio::File::for_path).collect();
    if !gfiles.is_empty() && info.supports_files() {
        info.launch(&gfiles, ctx).map_err(|e| e.to_string())
    } else if !gfiles.is_empty() && info.supports_uris() {
        let uris: Vec<String> = gfiles.iter().map(|f| f.uri().to_string()).collect();
        let refs: Vec<&str> = uris.iter().map(String::as_str).collect();
        info.launch_uris(&refs, ctx).map_err(|e| e.to_string())
    } else {
        info.launch(&[], ctx).map_err(|e| e.to_string())
    }
}

#[cfg(test)]
mod tests {
    const CERT: &str = "-----BEGIN CERTIFICATE-----
MIIBhjCCAS2gAwIBAgIUI8mBSosLZ+aCjZfMAUrRk6jgXGUwCgYIKoZIzj0EAwIw
GTEXMBUGA1UEAwwOTG9jYWxTZW5kIFVzZXIwHhcNMjYxMTI5MjAzODAyWhcNMzYx
MTI2MjAzODAyWjAZMRcwFQYDVQQDDA5Mb2NhbFNlbmQgVXNlcjBZMBMGByqGSM49
AgEGCCqGSM49AwEHA0IABPjfpmCAUgSBpgFTtzmS8PLI2/iVIBK4gur4D5G4jf3N
JyodRPGO6S/tgBmTQOJl1n9ewYvYzsyWExjiwrS+DrijUzBRMB0GA1UdDgQWBBQI
RJl22prbcNZTNr2RgDukhWf0hzAfBgNVHSMEGDAWgBQIRJl22prbcNZTNr2RgDuk
hWf0hzAPBgNVHRMBAf8EBTADAQH/MAoGCCqGSM49BAMCA0cAMEQCIDSCOv3w0LQY
HLN2T5Cmv++t+QU22/JsZiAczZkA0WOlAiAkYf1a3piiSCxq+ZbGbIn5pgYl/ISJ
n5ULIAH2sEGrfA==
-----END CERTIFICATE-----";
    const FINGERPRINT: &str = "4A9668DD4A77B24171EF1AFAC0E82C2310F154CCC5F7F0A3D21A0D33D0CE6204";

    #[test]
    fn a_device_is_pinned_only_when_its_certificate_matches_its_fingerprint() {
        let said = format!("Subject:CN = LocalSend User\nIssuer:CN = LocalSend User\nCert:{CERT}\nStart date:Nov 29\n");
        let cert = super::first_cert(&said).unwrap();
        assert_eq!(super::pin_for(&cert, FINGERPRINT), Ok("sha256//GzwSDk5biQ5fdVNEWbR4YmHpOihWM13d2aphswNE40A=".into()));
        assert!(super::pin_for(&cert, &FINGERPRINT.to_lowercase()).is_ok());
        assert!(super::pin_for(&cert, &FINGERPRINT.replace('4', "5")).is_err());
        assert!(super::pin_for(&cert, "").is_err());
        assert!(super::first_cert("curl: (7) Failed to connect").is_none());
    }

    #[test]
    fn a_broken_certificate_has_no_public_key() {
        let cert = super::first_cert(CERT).unwrap();
        for cut in [0, 1, 4, 40, cert.len() / 2, cert.len() - 1] {
            assert!(super::public_key(&cert[..cut]).is_none(), "{cut}");
        }
        assert!(super::public_key(&[0x30, 0x84, 0xff, 0xff, 0xff, 0xff]).is_none());
    }

    #[test]
    fn upload_streams_a_single_literal_path_as_post() {
        use std::os::unix::ffi::OsStrExt;
        let file = std::path::Path::new(std::ffi::OsStr::from_bytes(b"/tmp/[1-3] a\xff"));
        let cmd = super::upload(super::curl(), file, "http://localhost/upload");
        let args: Vec<_> = cmd.get_args().collect();
        assert!(args.iter().any(|arg| *arg == "--globoff"));
        assert!(args.windows(2).any(|a| a[0] == "-T" && a[1] == file.as_os_str()));
        assert!(args.windows(2).any(|a| a[0] == "-X" && a[1] == "POST"));
        assert!(!args.iter().any(|arg| *arg == "--data-binary"));
    }

    #[test]
    fn follows_the_bar_curl_draws_over_itself() {
        /// Hands out a few bytes at a time, as a pipe does.
        struct Slow<'a>(&'a [u8]);
        impl std::io::Read for Slow<'_> {
            fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
                let n = self.0.len().min(7).min(buf.len());
                buf[..n].copy_from_slice(&self.0[..n]);
                self.0 = &self.0[n..];
                Ok(n)
            }
        }
        let mut seen = Vec::new();
        super::follow(Slow(b"\r#=#=#    \r##      12.5%\r##      12.6%\r######  69.9%\r######## 100.0%\n"), |p| seen.push((p * 1000.0).round() as i32));
        assert_eq!(seen, [125, 699, 1000]);
        assert_eq!(super::percent(b"curl: (7) Failed"), None);
    }

    #[test]
    fn reports_partial_sends() {
        assert_eq!(super::send_result(2, 2), Ok(()));
        assert_eq!(super::send_result(1, 2), Err("Sent 1 of 2".into()));
        assert_eq!(super::send_result(0, 2), Err("Sent 0 of 2".into()));
    }
}
