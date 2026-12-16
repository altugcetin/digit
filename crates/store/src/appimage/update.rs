//! Updates for installed AppImages, from the update information their makers put in them (the
//! `.upd_info` section): a zsync file's address, or a GitHub release that carries one. The zsync
//! file's header names the newest build, its size and its SHA-1. When that SHA-1 isn't the
//! installed file's, the whole new file is downloaded, checked against it and put in its place
//! through the same commit as an install. AppImages without the information, or that update
//! themselves, are left alone.
use super::{Installed, Publish, commit, dir, file_version, inspect, slug, stamp};
use gtk::{gio, glib};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex};

/// What the check found for one installed AppImage.
#[derive(Clone, Debug, PartialEq)]
pub enum Check {
    /// It carries no update information Digit can follow.
    Unknown,
    Current,
    Available(Offer),
    Failed(String),
}

/// The newest build, as its zsync file describes it.
#[derive(Clone, Debug, PartialEq)]
pub struct Offer {
    url: String,
    sha1: String,
    length: u64,
    /// The new file's name, as published.
    file: String,
    pub version: String,
}

/// Where the update information points.
#[derive(Debug, PartialEq)]
enum Source {
    Zsync(String),
    GitHub { owner: String, repo: String, tag: String, pattern: String },
}

/// The `.upd_info` section of a 64-bit little-endian ELF file, without its padding.
fn update_info(path: &Path) -> Option<String> {
    use std::io::{Read, Seek, SeekFrom};
    let mut f = std::fs::File::open(path).ok()?;
    let mut read = |at: u64, len: u64| -> Option<Vec<u8>> {
        let mut buf = vec![0u8; usize::try_from(len).ok()?];
        f.seek(SeekFrom::Start(at)).ok()?;
        f.read_exact(&mut buf).ok()?;
        Some(buf)
    };
    let h = read(0, 64)?;
    if &h[..4] != b"\x7fELF" || h[4] != 2 || h[5] != 1 {
        return None;
    }
    let u16_at = |b: &[u8], at: usize| u16::from_le_bytes(b[at..at + 2].try_into().unwrap_or_default()) as u64;
    let u32_at = |b: &[u8], at: usize| u32::from_le_bytes(b[at..at + 4].try_into().unwrap_or_default()) as u64;
    let u64_at = |b: &[u8], at: usize| u64::from_le_bytes(b[at..at + 8].try_into().unwrap_or_default());
    let (shoff, size, count, names) = (u64_at(&h, 0x28), u16_at(&h, 0x3a), u16_at(&h, 0x3c), u16_at(&h, 0x3e));
    if size < 64 || count > 1024 || names >= count {
        return None;
    }
    let table = read(shoff, size * count)?;
    let header = |i: u64| &table[(i * size) as usize..(i * size + 64) as usize];
    let strings = header(names);
    let (at, len) = (u64_at(strings, 0x18), u64_at(strings, 0x20));
    if len > 1 << 16 {
        return None;
    }
    let strings = read(at, len)?;
    (0..count).find_map(|i| {
        let sh = header(i);
        let name = strings.get(u32_at(sh, 0) as usize..)?;
        if !name.starts_with(b".upd_info\0") {
            return None;
        }
        let (at, len) = (u64_at(sh, 0x18), u64_at(sh, 0x20));
        if len > 4096 {
            return None;
        }
        let bytes = read(at, len)?;
        let text = String::from_utf8_lossy(&bytes).trim_matches(char::from(0)).trim().to_string();
        (!text.is_empty()).then_some(text)
    })
}

fn source(info: &str) -> Option<Source> {
    let plain = |s: &str| !s.is_empty() && s.chars().all(|c| c.is_ascii_alphanumeric() || "-_.".contains(c));
    match info.split('|').collect::<Vec<_>>().as_slice() {
        ["zsync", url] if url.starts_with("https://") => Some(Source::Zsync(url.to_string())),
        ["gh-releases-zsync", owner, repo, tag, pattern] if plain(owner) && plain(repo) && !tag.is_empty() && pattern.ends_with(".zsync") => {
            Some(Source::GitHub { owner: owner.to_string(), repo: repo.to_string(), tag: tag.to_string(), pattern: pattern.to_string() })
        }
        _ => None,
    }
}

/// `*` stands for any run of characters; everything else matches itself.
fn glob(pattern: &str, name: &str) -> bool {
    let parts: Vec<&str> = pattern.split('*').collect();
    let (first, last) = (parts[0], parts[parts.len() - 1]);
    if parts.len() == 1 {
        return pattern == name;
    }
    if !name.starts_with(first) || !name[first.len()..].ends_with(last) || name.len() < first.len() + last.len() {
        return false;
    }
    let mut rest = &name[first.len()..name.len() - last.len()];
    for part in &parts[1..parts.len() - 1] {
        match rest.find(part) {
            Some(at) => rest = &rest[at + part.len()..],
            None => return false,
        }
    }
    true
}

async fn fetch(args: &[&str]) -> Result<glib::Bytes, String> {
    let mut argv = vec!["curl", "-q", "-fsSL", "--proto", "=https", "--proto-redir", "=https"];
    argv.extend_from_slice(args);
    let argv: Vec<&std::ffi::OsStr> = argv.iter().map(std::ffi::OsStr::new).collect();
    let p = gio::Subprocess::newv(&argv, gio::SubprocessFlags::STDOUT_PIPE | gio::SubprocessFlags::STDERR_SILENCE)
        .map_err(|_| "Couldn't start curl".to_string())?;
    let (out, _) = p.communicate_future(None).await.map_err(|e| e.to_string())?;
    if !p.is_successful() {
        return Err("Couldn't reach the update server".into());
    }
    Ok(out.unwrap_or_else(|| glib::Bytes::from_static(b"")))
}

/// The address of the newest zsync file of a GitHub release.
async fn github(owner: &str, repo: &str, tag: &str, pattern: &str) -> Result<String, String> {
    let base = format!("https://api.github.com/repos/{owner}/{repo}/releases");
    let url = match tag {
        "latest" => format!("{base}/latest"),
        "latest-pre" | "latest-all" => format!("{base}?per_page=10"),
        tag => format!("{base}/tags/{}", glib::Uri::escape_string(tag, None, false)),
    };
    let body = fetch(&["--max-time", "20", "--max-filesize", "4194304", "-H", "Accept: application/vnd.github+json", &url]).await?;
    let json: serde_json::Value = serde_json::from_slice(&body).map_err(|_| "GitHub sent something unexpected".to_string())?;
    let release = match &json {
        serde_json::Value::Array(all) => all.iter().find(|r| !r["draft"].as_bool().unwrap_or(false)),
        one => Some(one),
    };
    release
        .and_then(|r| r["assets"].as_array())
        .into_iter()
        .flatten()
        .find(|a| a["name"].as_str().is_some_and(|n| glob(pattern, n)))
        .and_then(|a| a["browser_download_url"].as_str())
        .filter(|u| u.starts_with("https://"))
        .map(str::to_string)
        .ok_or_else(|| "The newest release has no update for this app".into())
}

/// The header of a zsync file: the newest build's name, size, address and SHA-1.
fn offer(header: &str, zsync: &str) -> Option<Offer> {
    let mut fields = HashMap::new();
    for line in header.lines() {
        if line.is_empty() {
            break;
        }
        if let Some((key, value)) = line.split_once(':') {
            fields.insert(key.trim().to_ascii_lowercase(), value.trim().to_string());
        }
    }
    let sha1 = fields.get("sha-1")?.to_ascii_lowercase();
    if sha1.len() != 40 || !sha1.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let length = fields.get("length")?.parse().ok().filter(|l| *l > 0)?;
    let file = fields.get("filename").cloned().unwrap_or_default();
    let target = fields.get("url").cloned().unwrap_or_else(|| file.clone());
    let url = if target.contains("://") {
        target.starts_with("https://").then_some(target)?
    } else {
        format!("{}/{}", zsync.rsplit_once('/')?.0, target.trim_start_matches('/'))
    };
    let version = file_version(Path::new(&file)).unwrap_or_default();
    Some(Offer { url, sha1, length, file, version })
}

/// SHA-1 of installed files, kept while the file stays the same.
static SUMS: LazyLock<Mutex<HashMap<PathBuf, Sum>>> = LazyLock::new(Mutex::default);

/// A file's size and modification time, and its SHA-1 then.
type Sum = (u64, i64, String);

fn sha1(path: &Path) -> std::io::Result<String> {
    use std::io::Read;
    use std::os::unix::fs::MetadataExt;
    let m = std::fs::metadata(path)?;
    let key = (m.len(), m.mtime());
    if let Some((len, mtime, sum)) = SUMS.lock().ok().and_then(|s| s.get(path).cloned())
        && (len, mtime) == key
    {
        return Ok(sum);
    }
    let mut sum = glib::Checksum::new(glib::ChecksumType::Sha1).ok_or_else(|| std::io::Error::other("no SHA-1"))?;
    let mut f = std::fs::File::open(path)?;
    let mut buf = vec![0u8; 1 << 20];
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        sum.update(&buf[..n]);
    }
    let sum = sum.string().unwrap_or_default().to_string();
    if let Ok(mut s) = SUMS.lock() {
        s.insert(path.to_owned(), (key.0, key.1, sum.clone()));
    }
    Ok(sum)
}

/// Asks the app's update server whether there is a newer build than the installed file.
pub async fn check(app: &Installed) -> Check {
    let file = app.file.clone();
    let Some(info) = gio::spawn_blocking(move || update_info(&file)).await.ok().flatten() else { return Check::Unknown };
    let Some(source) = source(&info) else { return Check::Unknown };
    let zsync = match source {
        Source::Zsync(url) => url,
        Source::GitHub { owner, repo, tag, pattern } => match github(&owner, &repo, &tag, &pattern).await {
            Ok(url) => url,
            Err(e) => return Check::Failed(e),
        },
    };
    // The header is at the start; the block sums after it can run to megabytes.
    let header = match fetch(&["--max-time", "20", "--range", "0-16383", "--max-filesize", "67108864", &zsync]).await {
        Ok(b) => String::from_utf8_lossy(&b[..b.len().min(16384)]).into_owned(),
        Err(e) => return Check::Failed(e),
    };
    let Some(offer) = offer(&header, &zsync) else { return Check::Failed("The update server sent something unexpected".into()) };
    let file = app.file.clone();
    match gio::spawn_blocking(move || sha1(&file)).await {
        Ok(Ok(sum)) if sum == offer.sha1 => Check::Current,
        Ok(Ok(_)) => Check::Available(offer),
        _ => Check::Failed("Couldn't read the installed file".into()),
    }
}

/// Downloads the offered build, checks it is the file the zsync header described and the same
/// app, and puts it in place of the installed one. `progress` gets the fraction downloaded.
pub async fn install(app: Installed, offer: Offer, progress: impl Fn(f64) + 'static) -> Result<Installed, String> {
    std::fs::create_dir_all(dir()).map_err(|e| e.to_string())?;
    let work = tempfile::Builder::new().prefix(".update-").tempdir_in(dir()).map_err(|e| e.to_string())?;
    let name = Path::new(&offer.file).file_name().and_then(|n| n.to_str())
        .filter(|n| n.to_ascii_lowercase().ends_with(".appimage") && !n.starts_with('.') && !n.contains(['\n', '\r']))
        .map_or_else(|| format!("{}.AppImage", slug(&app.name)), str::to_string);
    let target = work.path().join(name);
    let limit = (offer.length + 1).to_string();
    let argv = ["curl", "-q", "-fsSL", "--proto", "=https", "--proto-redir", "=https", "--max-filesize", &limit, "-o"];
    let mut argv: Vec<&std::ffi::OsStr> = argv.iter().map(std::ffi::OsStr::new).collect();
    argv.push(target.as_os_str());
    argv.push(offer.url.as_ref());
    let p = gio::Subprocess::newv(&argv, gio::SubprocessFlags::STDOUT_SILENCE | gio::SubprocessFlags::STDERR_SILENCE)
        .map_err(|_| "Couldn't start curl".to_string())?;
    let tick = {
        let (target, length) = (target.clone(), offer.length as f64);
        glib::timeout_add_local(std::time::Duration::from_millis(250), move || {
            let got = std::fs::metadata(&target).map_or(0, |m| m.len()) as f64;
            progress((got / length).clamp(0.0, 1.0));
            glib::ControlFlow::Continue
        })
    };
    let done = p.wait_future().await;
    tick.remove();
    done.map_err(|e| e.to_string())?;
    if !p.is_successful() {
        return Err("The download failed".into());
    }
    gio::spawn_blocking(move || {
        use std::os::unix::fs::PermissionsExt;
        let _work = work;
        if std::fs::metadata(&target).map_err(|e| e.to_string())?.len() != offer.length || sha1(&target).map_err(|e| e.to_string())? != offer.sha1 {
            return Err("The download doesn't match what the update server described".to_string());
        }
        std::fs::set_permissions(&target, std::fs::Permissions::from_mode(0o755)).map_err(|e| e.to_string())?;
        let mut p = inspect(&target, true)?;
        if !app.id.is_empty() && !app.id.eq_ignore_ascii_case(&p.id) {
            return Err("The download is a different app".into());
        }
        if p.version.is_empty() {
            p.version = offer.version.clone();
        }
        p.previous_stamp = Some(stamp(&app.file).map_err(|e| e.to_string())?);
        p.old_version = app.version.clone();
        p.previous = Some(app);
        let from = target.clone();
        let publish: Publish = Box::new(move |to: &Path| std::fs::hard_link(&from, to));
        commit(&p, Some(publish)).map_err(|e| e.to_string())
    })
    .await
    .map_err(|_| "Couldn't install the update".to_string())?
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn update_information_names_a_zsync_file_or_a_github_release() {
        assert_eq!(source("zsync|https://example.org/App.AppImage.zsync"), Some(Source::Zsync("https://example.org/App.AppImage.zsync".into())));
        assert_eq!(source("zsync|http://example.org/App.AppImage.zsync"), None);
        assert_eq!(
            source("gh-releases-zsync|owner|repo|latest|App-*x86_64.AppImage.zsync"),
            Some(Source::GitHub { owner: "owner".into(), repo: "repo".into(), tag: "latest".into(), pattern: "App-*x86_64.AppImage.zsync".into() })
        );
        assert_eq!(source("gh-releases-zsync|own/er|repo|latest|App.zsync"), None);
        assert_eq!(source("pling-v1-zsync|1234"), None);
    }

    #[test]
    fn release_assets_match_their_pattern() {
        assert!(glob("App-*x86_64.AppImage.zsync", "App-2.1.0-x86_64.AppImage.zsync"));
        assert!(glob("App-*-*.zsync", "App-2-x.zsync"));
        assert!(!glob("App-*x86_64.AppImage.zsync", "App-2.1.0-aarch64.AppImage.zsync"));
        assert!(!glob("App-*", "Other-1"));
        assert!(glob("App.zsync", "App.zsync"));
        assert!(!glob("ab*ba", "aba"));
    }

    #[test]
    fn a_zsync_header_gives_the_build_and_resolves_its_address() {
        let header = "zsync: 0.6.2\nFilename: App-2.0-x86_64.AppImage\nMTime: x\nBlocksize: 2048\nLength: 1234\nHash-Lengths: 2,2,5\nURL: App-2.0-x86_64.AppImage\nSHA-1: 0123456789ABCDEF0123456789abcdef01234567\n\n\u{1}\u{2}";
        let o = offer(header, "https://example.org/dl/App.zsync").unwrap();
        assert_eq!(o.url, "https://example.org/dl/App-2.0-x86_64.AppImage");
        assert_eq!(o.sha1, "0123456789abcdef0123456789abcdef01234567");
        assert_eq!((o.length, o.version.as_str()), (1234, "2.0"));
        assert!(offer(&header.replace("URL: App", "URL: http://other.org/App"), "https://example.org/App.zsync").is_none());
        assert!(offer(&header.replace("Length: 1234", "Length: 0"), "https://example.org/App.zsync").is_none());
    }

    #[test]
    fn the_update_section_is_read_from_the_elf_section_table() {
        // A minimal ELF: header, the section names, the update text, then three section headers.
        let names = b"\0.shstrtab\0.upd_info\0";
        let info = b"zsync|https://example.org/a.zsync\0\0\0";
        let (names_at, info_at) = (64u64, 64 + names.len() as u64);
        let shoff = info_at + info.len() as u64;
        let mut f = vec![0u8; 64];
        f[..4].copy_from_slice(b"\x7fELF");
        f[4] = 2;
        f[5] = 1;
        f[0x28..0x30].copy_from_slice(&shoff.to_le_bytes());
        f[0x3a..0x3c].copy_from_slice(&64u16.to_le_bytes());
        f[0x3c..0x3e].copy_from_slice(&3u16.to_le_bytes());
        f[0x3e..0x40].copy_from_slice(&1u16.to_le_bytes());
        f.extend_from_slice(names);
        f.extend_from_slice(info);
        let section = |name: u32, at: u64, len: u64| {
            let mut s = vec![0u8; 64];
            s[..4].copy_from_slice(&name.to_le_bytes());
            s[0x18..0x20].copy_from_slice(&at.to_le_bytes());
            s[0x20..0x28].copy_from_slice(&len.to_le_bytes());
            s
        };
        f.extend(section(0, 0, 0));
        f.extend(section(1, names_at, names.len() as u64));
        f.extend(section(11, info_at, info.len() as u64));
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.AppImage");
        std::fs::write(&path, f).unwrap();
        assert_eq!(update_info(&path).as_deref(), Some("zsync|https://example.org/a.zsync"));
    }
}
