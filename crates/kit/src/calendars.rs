//! Subscribed calendars: where they are, how to sign in to them, and downloading one.
//!
//! config.toml lists the addresses, with a user name if there is one ("https://me@host/cal").
//! Passwords, and the names calendars give themselves, are in a file of their own that only
//! the user can read, so a shared or copied config.toml doesn't take them along.

use std::collections::BTreeMap;
use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Stdio};

pub const KEY: &str = "calendars";
const LARGEST: u64 = 20_000_000;

#[derive(Clone, Default, PartialEq)]
pub struct Calendar {
    /// A web address without the user name, or a file's path.
    pub address: String,
    pub user: String,
    pub password: String,
    /// What the calendar calls itself, once it has been read.
    pub name: String,
}

#[derive(Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
struct Kept {
    #[serde(skip_serializing_if = "String::is_empty")]
    name: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    password: String,
}

/// Why a calendar couldn't be read.
#[derive(Debug, PartialEq, Eq)]
pub enum Trouble { SignIn, Missing, Unreachable, Untrusted, NotACalendar, NoCurl, Failed }

impl Trouble {
    pub fn said(&self) -> &'static str {
        match self {
            Self::SignIn => "The user name or password wasn't accepted",
            Self::Missing => "There's nothing at that address",
            Self::Unreachable => "Couldn't reach that server",
            Self::Untrusted => "The server's certificate isn't trusted",
            Self::NotACalendar => "That isn't a calendar",
            Self::NoCurl => "curl isn't installed, and calendars are read with it",
            Self::Failed => "Couldn't read that calendar",
        }
    }
}

/// Where a web address's host starts.
fn host_at(address: &str) -> Option<usize> {
    ["https://", "http://", "webcal://"].iter().find(|s| address.get(..s.len()).is_some_and(|a| a.eq_ignore_ascii_case(s))).map(|s| s.len())
}

impl Calendar {
    /// Reads an address as it's typed or kept, taking a user name and password out of it.
    pub fn new(source: &str) -> Self {
        let source = source.trim();
        let Some(at) = host_at(source) else { return Self { address: source.to_string(), ..Self::default() } };
        let (scheme, rest) = source.split_at(at);
        let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
        let Some(sign) = rest[..end].rfind('@') else { return Self { address: source.to_string(), ..Self::default() } };
        let (user, password) = rest[..sign].split_once(':').unwrap_or((&rest[..sign], ""));
        let plain = |s: &str| gtk::glib::Uri::unescape_string(s, None).map_or_else(|| s.to_string(), |s| s.to_string());
        Self { address: format!("{scheme}{}", &rest[sign + 1..]), user: plain(user), password: plain(password), name: String::new() }
    }

    pub fn online(&self) -> bool { host_at(&self.address).is_some() }

    /// Whether what's sent can be read on the way.
    pub fn open(&self) -> bool { self.address.get(..7).is_some_and(|a| a.eq_ignore_ascii_case("http://")) }

    /// How config.toml has it: never with the password.
    fn source(&self) -> String {
        match host_at(&self.address) {
            Some(at) if !self.user.is_empty() => {
                let (scheme, rest) = self.address.split_at(at);
                format!("{scheme}{}@{rest}", gtk::glib::Uri::escape_string(&self.user, None, false))
            }
            _ => self.address.clone(),
        }
    }

    pub fn is(&self, other: &Self) -> bool { self.source() == other.source() }

    /// The server it's on, or the file it is. The rest of an address can be a secret by itself.
    pub fn place(&self) -> &str {
        match host_at(&self.address) {
            Some(at) => { let rest = &self.address[at..]; &rest[..rest.find(['/', '?', '#']).unwrap_or(rest.len())] }
            None => &self.address,
        }
    }

    pub fn title(&self) -> &str {
        if !self.name.is_empty() { return &self.name; }
        if self.online() { return self.place(); }
        std::path::Path::new(&self.address).file_stem().and_then(|n| n.to_str()).unwrap_or(&self.address)
    }

    /// What's wrong with it before it's even tried.
    pub fn problem(&self) -> Option<&'static str> {
        if self.address.is_empty() { return Some("Type the calendar's address"); }
        // They'd end the line they are on in what curl is told.
        if [&self.address, &self.user, &self.password].iter().any(|s| s.chars().any(char::is_control)) { return Some("It has characters that can't be used"); }
        if !self.online() {
            let path = ["/", "~/"].iter().any(|s| self.address.starts_with(s));
            return (!path).then_some("The address starts with https://");
        }
        if self.place().is_empty() { return Some("The address has no server in it"); }
        if self.user.contains(':') { return Some("A user name can't have a colon in it"); }
        (self.user.is_empty() && !self.password.is_empty()).then_some("Type the user name too")
    }

    /// What curl is told, on its input: an argument could be read by any program.
    fn told(&self) -> Vec<u8> {
        let quoted = |s: &str| s.replace('\\', "\\\\").replace('"', "\\\"");
        let at = host_at(&self.address).unwrap_or(0);
        let scheme = if self.open() { "http://" } else { "https://" };
        let mut told = format!("url = \"{scheme}{}\"\n", quoted(&self.address[at..]));
        if !self.user.is_empty() { told += &format!("user = \"{}:{}\"\n", quoted(&self.user), quoted(&self.password)); }
        // A password that set out encrypted stays so.
        told += &format!("proto-redir = \"={}\"\n", if self.user.is_empty() || self.open() { "http,https" } else { "https" });
        told.into_bytes()
    }

    /// Reads the calendar, for as long as that takes: not for the main thread.
    pub fn fetch(&self) -> Result<String, Trouble> {
        if self.problem().is_some() { return Err(Trouble::Failed); }
        let bytes = if self.online() { self.download()? } else {
            let path = crate::prefs::home(&self.address);
            let about = std::fs::metadata(&path).map_err(|_| Trouble::Missing)?;
            if !about.is_file() || about.len() > LARGEST { return Err(Trouble::NotACalendar); }
            std::fs::read(path).map_err(|_| Trouble::Failed)?
        };
        let start = bytes[..bytes.len().min(4096)].to_ascii_uppercase();
        // A sign-in page can come in its place.
        if !start.windows(15).any(|w| w == b"BEGIN:VCALENDAR") { return Err(Trouble::NotACalendar); }
        Ok(String::from_utf8_lossy(&bytes).into_owned())
    }

    fn download(&self) -> Result<Vec<u8>, Trouble> {
        let mut child = Command::new("curl").args(ARGS).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn()
            .map_err(|e| if e.kind() == std::io::ErrorKind::NotFound { Trouble::NoCurl } else { Trouble::Failed })?;
        let mut told = self.told();
        // Closed once written, or curl would wait for more.
        if let Some(mut input) = child.stdin.take() { let _ = input.write_all(&told); }
        crate::secret::wipe(&mut told);
        let out = child.wait_with_output().map_err(|_| Trouble::Failed)?;
        if out.status.success() { return Ok(out.stdout); }
        Err(match (out.status.code(), String::from_utf8_lossy(&out.stderr).trim()) {
            (Some(22), "401" | "403" | "407") => Trouble::SignIn,
            (Some(22), "404" | "410") => Trouble::Missing,
            (Some(5..=7 | 28 | 52 | 56), _) => Trouble::Unreachable,
            (Some(35 | 51 | 58 | 60 | 77), _) => Trouble::Untrusted,
            _ => Trouble::Failed,
        })
    }
}

const ARGS: [&str; 17] = ["--disable", "--silent", "--fail", "--globoff", "--location", "--max-redirs", "10", "--proto", "=http,https", "--max-time", "20", "--max-filesize", "20000000", "--write-out", "%{stderr}%{http_code}", "--config", "-"];

/// What a calendar calls itself.
pub fn name(text: &str) -> Option<String> {
    let mut lines = text.lines().take(200).skip_while(|l| !l.get(..12).is_some_and(|l| l.eq_ignore_ascii_case("X-WR-CALNAME")));
    let mut name = lines.next()?.split_once(':')?.1.to_string();
    for more in lines.map_while(|l| l.strip_prefix([' ', '\t'])) { name += more; }
    let name = name.replace("\\,", ",").replace("\\;", ";").trim().chars().filter(|c| !c.is_control()).take(80).collect::<String>();
    (!name.is_empty()).then_some(name)
}

/// The file with the passwords and names.
pub fn path() -> PathBuf {
    gtk::glib::user_data_dir().join("digit/calendars.toml")
}

fn kept() -> Result<BTreeMap<String, Kept>, String> {
    match std::fs::read_to_string(path()) {
        // Its error would quote the line, and that can be a password.
        Ok(text) => toml::from_str(&text).map_err(|_| format!("{} has an error, so nothing was saved", path().display())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(BTreeMap::new()),
        Err(e) => Err(format!("{} could not be read, so nothing was saved: {e}", path().display())),
    }
}

fn keep(all: &BTreeMap<String, Kept>) -> Result<(), String> {
    if all.is_empty() && !path().exists() { return Ok(()); }
    let text = toml::to_string(all).map_err(|_| "Could not save the calendar's password".to_string())?;
    crate::atomic::write_mode(&path(), text.as_bytes(), 0o600).map_err(|e| e.to_string())
}

/// The calendars config.toml lists as `sources`, with how to sign in to them.
pub fn of(sources: &[String]) -> Vec<Calendar> {
    let kept = kept().unwrap_or_default();
    let mut all: Vec<Calendar> = Vec::new();
    for source in sources {
        let mut c = Calendar::new(source);
        if let Some(k) = kept.get(&c.source()) {
            c.name = k.name.clone();
            if c.password.is_empty() { c.password = k.password.clone(); }
        }
        if !c.address.is_empty() && !all.iter().any(|o| o.is(&c)) { all.push(c); }
    }
    all
}

pub fn read() -> Vec<Calendar> { of(&crate::prefs::list(&crate::prefs::read(), KEY)) }

/// Saves the list. A password written into an address by hand moves out of config.toml.
pub fn save(all: &[Calendar]) -> Result<(), String> {
    let mut now = kept()?;
    let new: BTreeMap<String, Kept> = all.iter().filter(|c| !c.name.is_empty() || !c.password.is_empty()).map(|c| (c.source(), Kept { name: c.name.clone(), password: c.password.clone() })).collect();
    let names: Vec<String> = new.keys().cloned().collect();
    // What was there stays until config.toml no longer needs it, in case that can't be saved.
    now.extend(new);
    keep(&now)?;
    crate::prefs::set(KEY, toml::Value::Array(all.iter().map(|c| toml::Value::String(c.source())).collect()))?;
    let before = now.len();
    now.retain(|source, _| names.contains(source));
    if now.len() < before { keep(&now)?; }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_and_password_come_out_of_an_address_and_only_the_name_goes_back() {
        let c = Calendar::new(" https://me%40home:p%3Aa%40ss@cal.example:5233/me/x.ics?a=b@c ");
        assert_eq!((c.address.as_str(), c.user.as_str(), c.password.as_str()), ("https://cal.example:5233/me/x.ics?a=b@c", "me@home", "p:a@ss"));
        assert_eq!(c.source(), "https://me%40home@cal.example:5233/me/x.ics?a=b@c");
        assert_eq!(c.place(), "cal.example:5233");
        let again = Calendar::new(&c.source());
        assert_eq!((again.address, again.user, again.password), (c.address, c.user, String::new()));
        for plain in ["https://host/a@b.ics", "webcal://host/x", "~/Documents/a@b.ics", "/srv/x.ics"] {
            let c = Calendar::new(plain);
            assert_eq!((c.source().as_str(), c.user.as_str()), (plain, ""));
        }
        assert_eq!((Calendar::new("~/Documents/Work.ics").title(), Calendar::new("https://host/secret").title()), ("Work", "host"));
    }

    #[test]
    fn curl_is_told_the_address_and_password_only_on_its_input() {
        let c = Calendar { address: "webcal://host/{a}\"\\".into(), user: "me".into(), password: "a\"b\\c".into(), ..Calendar::default() };
        assert_eq!(String::from_utf8(c.told()).unwrap(), "url = \"https://host/{a}\\\"\\\\\"\nuser = \"me:a\\\"b\\\\c\"\nproto-redir = \"=https\"\n");
        assert_eq!(ARGS[0], "--disable");
        assert!(ARGS.ends_with(&["--config", "-"]) && ARGS.windows(2).any(|w| w == ["--proto", "=http,https"]));
        for bad in ["https://host/\nurl = \"file:///etc/passwd\"", "ftp://host/x", "-o/home/a/.bashrc", "file:///etc/passwd", "", "https:///x"] {
            assert!(Calendar::new(bad).problem().is_some(), "{bad}");
            assert_eq!(Calendar::new(bad).fetch(), Err(Trouble::Failed));
        }
        assert!(Calendar { address: "https://h/".into(), user: "a:b".into(), ..Calendar::default() }.problem().is_some());
        assert!(Calendar { address: "https://h/".into(), password: "x".into(), ..Calendar::default() }.problem().is_some());
    }

    #[test]
    fn a_calendar_says_its_name() {
        assert_eq!(name("BEGIN:VCALENDAR\r\nX-WR-CALNAME:Work\\, and\r\n  home\r\nX-WR-TIMEZONE:UTC\r\n").as_deref(), Some("Work, and home"));
        assert_eq!(name("BEGIN:VCALENDAR\nX-WR-CALNAME:\n"), None);
        assert_eq!(name("BEGIN:VCALENDAR\nEND:VCALENDAR"), None);
    }

    #[test]
    fn passwords_stay_out_of_the_settings_and_leave_with_their_calendar() {
        const CASE: &str = "calendars::tests::passwords_stay_out_of_the_settings_and_leave_with_their_calendar";
        if std::env::var_os("DIGIT_CALENDARS_TEST").is_none() {
            let dir = std::env::temp_dir().join(format!("digit-calendars-test-{}", std::process::id()));
            let out = Command::new(std::env::current_exe().unwrap()).args(["--exact", CASE, "--nocapture"]).env("DIGIT_CALENDARS_TEST", "1").env("XDG_CONFIG_HOME", dir.join("c")).env("XDG_DATA_HOME", dir.join("d")).output().unwrap();
            let _ = std::fs::remove_dir_all(&dir);
            assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
            return;
        }
        use std::os::unix::fs::PermissionsExt;
        let settings = || std::fs::read_to_string(crate::prefs::path()).unwrap();
        // One written by hand, the way it had to be.
        crate::prefs::set(KEY, toml::Value::Array(vec!["https://me:hunter2@host/cal/".into(), "~/x.ics".into()])).unwrap();
        let mut all = read();
        assert_eq!((all.len(), all[0].password.as_str()), (2, "hunter2"));
        assert!(!path().exists());
        all[0].name = "Mine".into();
        save(&all).unwrap();
        assert!(!settings().contains("hunter2") && settings().contains("https://me@host/cal/"));
        assert_eq!(std::fs::metadata(path()).unwrap().permissions().mode() & 0o777, 0o600);
        assert!(read() == all);
        // Settings that can't be saved lose nothing.
        std::fs::write(crate::prefs::path(), "broken [").unwrap();
        assert!(save(&[]).is_err());
        assert!(std::fs::read_to_string(path()).unwrap().contains("hunter2"));
        crate::prefs::set(KEY, toml::Value::Array(Vec::new())).unwrap_err();
        std::fs::remove_file(crate::prefs::path()).unwrap();
        save(&all[1..]).unwrap();
        assert!(!std::fs::read_to_string(path()).unwrap().contains("hunter2"));
        // A file that can't be read is left alone.
        std::fs::write(path(), "secret = [").unwrap();
        let e = save(&all).unwrap_err();
        assert!(!e.contains("secret = ["), "{e}");
        assert_eq!(std::fs::read_to_string(path()).unwrap(), "secret = [");
    }

    #[test]
    fn a_server_gets_the_password_and_says_whats_wrong() {
        use std::io::{BufRead, BufReader};
        if Command::new("curl").arg("--version").output().is_err() { return; }
        let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let at = server.local_addr().unwrap();
        std::thread::spawn(move || for stream in server.incoming() {
            let mut stream = stream.unwrap();
            let lines: Vec<String> = BufReader::new(stream.try_clone().unwrap()).lines().map_while(Result::ok).take_while(|l| !l.is_empty()).collect();
            // me:p"w
            let known = lines.iter().any(|l| l.eq_ignore_ascii_case("authorization: basic bWU6cCJ3"));
            let (status, body) = match lines[0].split(' ').nth(1).unwrap() {
                "/open" => ("200 OK", "BEGIN:VCALENDAR\nEND:VCALENDAR"),
                "/page" => ("200 OK", "<html>Sign in</html>"),
                "/mine" if known => ("200 OK", "BEGIN:VCALENDAR\nX-WR-CALNAME:Mine\nEND:VCALENDAR"),
                "/mine" => ("401 Unauthorized", ""),
                _ => ("404 Not Found", ""),
            };
            let _ = write!(stream, "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
        });
        let get = |path: &str, user: &str, password: &str| Calendar { address: format!("http://{at}/{path}"), user: user.into(), password: password.into(), ..Calendar::default() }.fetch();
        assert!(get("open", "", "").is_ok());
        assert_eq!(name(&get("mine", "me", "p\"w").unwrap()).as_deref(), Some("Mine"));
        assert_eq!([get("mine", "", ""), get("mine", "me", "no"), get("gone", "", ""), get("page", "", "")], [Err(Trouble::SignIn), Err(Trouble::SignIn), Err(Trouble::Missing), Err(Trouble::NotACalendar)]);
        assert_eq!(Calendar::new("http://127.0.0.1:1/x").fetch(), Err(Trouble::Unreachable));
    }
}
