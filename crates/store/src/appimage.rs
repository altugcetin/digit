//! AppImages installed from a file: kept in ~/Applications, with a launcher and an icon so the app
//! grid and Spotlight find them. Each launcher Digit writes carries `X-Digit-AppImage`, which is how
//! the Store lists and removes them later.
use gtk::{gio, glib, prelude::*};
use std::path::{Path, PathBuf};

pub mod update;

/// Puts the new AppImage at the path given, failing if something is already there.
type Publish = Box<dyn FnOnce(&Path) -> std::io::Result<()> + Send>;

const ID: &str = "X-Digit-AppImage-Id";
const VERSION: &str = "X-Digit-AppImage-Version";
const KEY: &str = "X-Digit-AppImage";

/// Where installed AppImages live.
pub fn dir() -> PathBuf {
    glib::home_dir().join("Applications")
}

fn launchers() -> PathBuf {
    glib::user_data_dir().join("applications")
}

fn icons() -> PathBuf {
    glib::user_data_dir().join("icons/digit-appimage")
}

/// An installed AppImage, as its launcher describes it.
#[derive(Clone, Debug, PartialEq)]
pub struct Installed {
    id: String,
    pub version: String,
    pub name: String,
    pub comment: String,
    pub icon: Option<PathBuf>,
    pub file: PathBuf,
    pub launcher: PathBuf,
}

/// Keep the extracted icon alive until the sheet closes or the install finishes.
pub struct Peek {
    _work: tempfile::TempDir,
    pub name: String,
    pub version: String,
    pub comment: String,
    pub icon: Option<PathBuf>,
    id: String,
    original: String,
    source: PathBuf,
    stamp: Stamp,
    previous: Option<Installed>,
    previous_stamp: Option<Stamp>,
    pub old_version: String,
}

#[derive(PartialEq)]
struct Stamp(u64, u64, u64, i64, i64);

fn stamp(path: &Path) -> std::io::Result<Stamp> {
    use std::os::unix::fs::MetadataExt;
    let m = std::fs::metadata(path)?;
    Ok(Stamp(m.dev(), m.ino(), m.len(), m.ctime(), m.ctime_nsec()))
}

fn version(s: &str) -> Option<semver::Version> {
    let s = s.trim_start_matches(['v', 'V']);
    let core = s.split(['-', '+']).next()?;
    let pad = match core.matches('.').count() {
        0 => ".0.0",
        1 => ".0",
        _ => "",
    };
    semver::Version::parse(&format!("{core}{pad}{}", &s[core.len()..])).ok()
}

fn file_version(path: &Path) -> Option<String> {
    let stem = path.file_stem()?.to_str()?;
    let parts: Vec<_> = stem.split(['_', '-']).collect();
    for (i, part) in parts.iter().enumerate().skip(1) {
        if (part.contains('.') || part.starts_with(['v', 'V'])) && version(part).is_some() {
            if let Some(next) = parts.get(i + 1)
                && ["alpha", "beta", "rc", "dev"].iter().any(|prefix| next.starts_with(prefix))
            {
                return Some(format!("{part}-{next}"));
            }
            return Some(part.to_string());
        }
    }
    None
}

impl Peek {
    pub fn action(&self) -> &'static str {
        use std::cmp::Ordering;
        if self.previous.is_none() {
            return "Install";
        }
        match version(&self.version).zip(version(&self.old_version)).map(|(new, old)| new.cmp_precedence(&old)) {
            Some(Ordering::Greater) => "Update",
            Some(Ordering::Less) => "Downgrade",
            _ => "Reinstall",
        }
    }

    pub fn replaces(&self) -> Option<&str> {
        self.previous.as_ref().map(|app| app.name.as_str())
    }
}

/// A file name turned into an app name: "Foo-1.2.3-x86_64.AppImage" reads "Foo".
fn name_of(path: &Path) -> String {
    let stem = path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    // The first "-1.2", "_v2" or "-x86_64" starts the part that isn't the name.
    let cut = stem.match_indices(['-', '_']).find(|(i, _)| {
        let rest = &stem[i + 1..];
        ["x86_64", "aarch64", "arm64", "amd64"].iter().any(|arch| rest.starts_with(arch))
            || rest.trim_start_matches(['v', 'V']).starts_with(|c: char| c.is_ascii_digit())
    }).map_or(stem.len(), |(i, _)| i);
    let name = stem[..cut].replace(['_', '-'], " ").trim().to_string();
    if name.is_empty() { stem } else { name }
}

/// Lowercase letters, digits and dashes, for file names Digit writes.
fn slug(name: &str) -> String {
    let s: String = name.chars().map(|c| if c.is_ascii_alphanumeric() { c.to_ascii_lowercase() } else { '-' }).collect();
    let s = s.split('-').filter(|p| !p.is_empty()).collect::<Vec<_>>().join("-");
    if s.is_empty() { "app".into() } else { s.chars().take(48).collect() }
}

/// Where an AppImage's filesystem starts: right after its ELF runtime, at the end of the section
/// headers. `None` when the file isn't a 64-bit type 2 AppImage.
fn payload_offset(path: &Path) -> Option<u64> {
    use std::io::{Read, Seek, SeekFrom};
    let mut f = std::fs::File::open(path).ok()?;
    let mut h = [0u8; 64];
    f.read_exact(&mut h).ok()?;
    // ELF, 64-bit, little-endian, and the AppImage type 2 mark at byte 8.
    if &h[..4] != b"\x7fELF" || h[4] != 2 || h[5] != 1 || &h[8..11] != b"AI\x02" {
        return None;
    }
    let shoff = u64::from_le_bytes(h[0x28..0x30].try_into().ok()?);
    let shentsize = u16::from_le_bytes(h[0x3a..0x3c].try_into().ok()?) as u64;
    let shnum = u16::from_le_bytes(h[0x3c..0x3e].try_into().ok()?) as u64;
    let offset = shoff.checked_add(shentsize.checked_mul(shnum)?)?;
    let mut magic = [0u8; 4];
    f.seek(SeekFrom::Start(offset)).ok()?;
    f.read_exact(&mut magic).ok()?;
    (&magic == b"hsqs").then_some(offset)
}

/// Some builders put the release in the desktop filename. Only trim a
/// version-shaped suffix, never a number inside an explicit application ID.
fn desktop_stem(id: &str) -> &str {
    for (at, _) in id.match_indices(['-', '_']) {
        let suffix = &id[at + 1..];
        if at > 0 && (suffix.contains('.') || suffix.starts_with(['v', 'V'])) && version(suffix).is_some() {
            return &id[..at];
        }
    }
    id
}

/// Never invoke a downloaded runtime to inspect it, even if squashfs-tools is missing.
fn inspect(path: &Path, with_icons: bool) -> Result<Peek, String> {
    if !path.is_file() || path.to_string_lossy().contains(['\n', '\r']) {
        return Err("Choose a local AppImage file.".into());
    }
    let stamp = stamp(path).map_err(|e| e.to_string())?;
    let offset = payload_offset(path).ok_or("Only 64-bit type 2 AppImages are supported.")?;
    let work = tempfile::tempdir().map_err(|e| e.to_string())?;
    let root = work.path().join("root");
    let mut cmd = std::process::Command::new("unsquashfs");
    cmd.args(["-q", "-n", "-no-xattrs", "-o", &offset.to_string(), "-d"]).arg(&root).arg(path).arg("*.desktop");
    if with_icons {
        cmd.args(["*.png", "*.svg", ".DirIcon", "usr/share/icons/hicolor/*/apps/*.png",
            "usr/share/icons/hicolor/*/apps/*.svg", "usr/share/pixmaps/*.png", "usr/share/pixmaps/*.svg"]);
    }
    let result = cmd.output().map_err(|e| {
        if e.kind() == std::io::ErrorKind::NotFound { "Install squashfs-tools to read AppImages.".into() } else { e.to_string() }
    })?;
    if !result.status.success() {
        return Err("Couldn't read the AppImage.".into());
    }
    let desktop = std::fs::read_dir(&root).into_iter().flatten().flatten().map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|e| e == "desktop") && inside(&root, p).is_some()).min();
    let original = desktop.as_ref().and_then(|p| std::fs::read_to_string(p).ok()).unwrap_or_default();
    let value = |key| field(&original, key).filter(|v| !v.is_empty());
    let name = value("Name").unwrap_or_else(|| name_of(path));
    let desktop_id = desktop.as_ref().and_then(|d| d.file_stem()?.to_str()).map(desktop_stem)
        .filter(|id| !matches!(id.to_ascii_lowercase().as_str(), "app" | "default" | "appimage" | "electron" | "apprun"))
        .filter(|id| !id.contains(['\n', '\r']));
    let id = value("X-AppImage-Id").or_else(|| value("X-AppImage-ID"))
        .or_else(|| desktop_id.map(str::to_owned))
        .or_else(|| value("StartupWMClass").filter(|class| !class.eq_ignore_ascii_case("electron")))
        .unwrap_or_else(|| format!("name:{name}"));
    let version = value("X-AppImage-Version").or_else(|| file_version(path)).unwrap_or_default();
    let comment = value("Comment").unwrap_or_default();
    let icon = with_icons.then(|| pick_icon(&root, value("Icon").as_deref())).flatten();
    Ok(Peek { _work: work, source: path.to_owned(), stamp, original, name, id, version, comment,
        icon, previous: None, previous_stamp: None, old_version: String::new() })
}

fn preview(path: &Path) -> Result<Peek, String> {
    let mut p = inspect(path, true)?;
    let source = path.canonicalize().map_err(|e| e.to_string())?;
    for app in list().into_iter().filter(managed) {
        // Older Digit launchers omitted both identity and version. Read those from the installed image.
        let legacy = (app.id.is_empty() || desktop_stem(&app.id) != app.id)
            .then(|| inspect(&app.file, false).ok()).flatten();
        let id = legacy.as_ref().map_or(&app.id, |old| &old.id);
        let same = app.file.canonicalize().is_ok_and(|f| f == source);
        if !same && (id.is_empty() || !id.eq_ignore_ascii_case(&p.id)) {
            continue;
        }
        if p.previous.is_some() && !same {
            return Err("More than one installed AppImage matches this app.".into());
        }
        p.old_version = legacy.map_or_else(|| app.version.clone(), |old| old.version);
        p.previous_stamp = Some(stamp(&app.file).map_err(|e| e.to_string())?);
        p.previous = Some(app);
        if same { break; }
    }
    Ok(p)
}

pub async fn peek(path: &Path) -> Result<Peek, String> {
    let path = path.to_owned();
    gio::spawn_blocking(move || preview(&path)).await.map_err(|_| "Couldn't read the AppImage.")?
}

/// The value of `key` in the [Desktop Entry] group.
fn field(text: &str, key: &str) -> Option<String> {
    let mut main = false;
    for line in text.lines() {
        let line = line.trim();
        if line.starts_with('[') {
            main = line == "[Desktop Entry]";
        } else if main && let Some(v) = line.strip_prefix(key).and_then(|r| r.trim_start().strip_prefix('=')) {
            return Some(v.trim().to_string());
        }
    }
    None
}

/// The AppImage's launcher, rewritten to start the installed file: `Exec` and `TryExec` point at
/// it, D-Bus activation goes (the app isn't installed as a service), and the icon is a full path.
fn launcher_text(original: &str, file: &Path, icon: Option<&Path>, fallback_name: &str, id: &str, version: &str) -> String {
    let quoted = format!("\"{}\"", file.to_string_lossy().replace('\\', "\\\\").replace('"', "\\\""));
    let mut out = Vec::new();
    let mut main = false;
    let mut seen_main = false;
    for line in original.lines() {
        let t = line.trim();
        if t.starts_with('[') {
            if main {
                out.push(format!("{KEY}={}", file.to_string_lossy()));
            }
            main = t == "[Desktop Entry]";
            seen_main |= main;
            out.push(line.to_string());
            continue;
        }
        if main {
            let key = t.split('=').next().unwrap_or("").trim();
            match key {
                "Exec" => {
                    // Keep the field codes and arguments; replace only the program.
                    let rest = t.split_once('=').map(|(_, v)| v.trim()).unwrap_or("");
                    let args = if let Some(r) = rest.strip_prefix('"') { r.split_once('"').map(|(_, a)| a).unwrap_or("") } else { rest.split_once(' ').map(|(_, a)| a).unwrap_or("") };
                    out.push(format!("Exec={quoted} {}", args.trim()).trim_end().to_string());
                    continue;
                }
                "TryExec" | "DBusActivatable" | "Icon" | KEY | ID | VERSION => continue,
                _ if key.starts_with("X-AppImage") => continue,
                _ => {}
            }
        }
        out.push(line.to_string());
    }
    if !seen_main {
        out = vec!["[Desktop Entry]".into(), "Type=Application".into(), format!("Name={fallback_name}"), format!("Exec={quoted} %U")];
        main = true;
    }
    if main {
        out.push(format!("{KEY}={}", file.to_string_lossy()));
    }
    // TryExec and Icon go right under the group header, where readers look first.
    let at = out.iter().position(|l| l.trim() == "[Desktop Entry]").map_or(0, |i| i + 1);
    let mut extra = vec![format!("TryExec={}", file.to_string_lossy())];
    if !id.is_empty() {
        extra.push(format!("{ID}={id}"));
        extra.push(format!("{VERSION}={version}"));
    }
    if field(original, "Exec").is_none() && seen_main {
        extra.push(format!("Exec={quoted} %U"));
    }
    if let Some(icon) = icon {
        extra.push(format!("Icon={}", icon.to_string_lossy()));
    }
    for (i, l) in extra.into_iter().enumerate() {
        out.insert(at + i, l);
    }
    out.join("\n") + "\n"
}

fn inside(root: &Path, path: &Path) -> Option<PathBuf> {
    let real = path.canonicalize().ok()?;
    (real.starts_with(root) && real.is_file()).then_some(real)
}

/// Root icons are often links into the hicolor theme. Also handle bundles with no root link.
fn pick_icon(root: &Path, icon: Option<&str>) -> Option<PathBuf> {
    let name = icon.and_then(|n| Path::new(n).file_name()?.to_str()).unwrap_or("");
    let name = name.strip_suffix(".png").or_else(|| name.strip_suffix(".svg")).unwrap_or(name);
    let named = |dir: &Path| ["png", "svg"].into_iter().find_map(|ext| inside(root, &dir.join(format!("{name}.{ext}"))));
    named(root).or_else(|| inside(root, &root.join(".DirIcon"))).or_else(|| {
        let theme = root.join("usr/share/icons/hicolor");
        std::fs::read_dir(theme).ok()?.flatten().filter_map(|e| {
            let size = e.file_name();
            let size = size.to_str()?;
            let px = if size == "scalable" { u32::MAX } else { size.split_once('x')?.0.parse().ok()? };
            Some((px, named(&e.path().join("apps"))?))
        }).max_by_key(|(px, _)| *px).map(|(_, path)| path)
    }).or_else(|| named(&root.join("usr/share/pixmaps")))
}

fn available(dir: &Path, stem: &str, ext: &str) -> PathBuf {
    for n in 1u64.. {
        let name = if n == 1 { format!("{stem}.{ext}") } else { format!("{stem} ({n}).{ext}") };
        let path = dir.join(name);
        if std::fs::symlink_metadata(&path).is_err() {
            return path;
        }
    }
    unreachable!()
}

fn managed(app: &Installed) -> bool {
    app.file.parent() == Some(dir().as_path())
        && app.file.extension().is_some_and(|e| e.eq_ignore_ascii_case("AppImage"))
        && app.launcher.parent() == Some(launchers().as_path())
        && app.launcher.file_name().is_some_and(|n| n.to_string_lossy().starts_with("appimage-"))
}

fn lock() -> std::io::Result<std::fs::File> {
    let lock = std::fs::File::open(dir())?;
    lock.try_lock().map_err(|_| std::io::Error::other("Another AppImage installation is in progress."))?;
    Ok(lock)
}

/// Publish new files under unused names. The launcher is the single commit point.
/// If writing it fails, the old files and launcher are still in place.
fn commit(p: &Peek, staged: Option<Publish>) -> std::io::Result<Installed> {
    use std::io::Error;
    let _lock = lock()?;
    let old = p.previous.as_ref();
    let apps = list();
    if old.is_some_and(|app| !managed(app) || !apps.contains(app) || stamp(&app.file).ok() != p.previous_stamp)
        || apps.iter().any(|app| app.id.eq_ignore_ascii_case(&p.id) && Some(app) != old)
    {
        return Err(Error::other("The installed app changed. Open the file again."));
    }
    let slug = slug(&p.name);
    std::fs::create_dir_all(launchers())?;
    let launcher = old.map(|a| a.launcher.clone()).unwrap_or_else(|| available(&launchers(), &format!("appimage-{slug}"), "desktop"));
    let mut file = p.source.clone();
    let mut added = Vec::new();
    let result = (|| {
        if let Some(publish) = staged {
            let stem = p.source.file_stem().unwrap_or_default().to_string_lossy();
            file = available(&dir(), &stem, "AppImage");
            publish(&file)?;
            added.push(file.clone());
        } else {
            use std::os::unix::fs::PermissionsExt;
            let mode = file.metadata()?.permissions().mode();
            if mode & 0o100 == 0 {
                std::fs::set_permissions(&file, std::fs::Permissions::from_mode((mode & 0o777) | 0o100))?;
            }
        }
        let icon = if let Some(src) = &p.icon {
            std::fs::create_dir_all(icons())?;
            let ext = if src.extension().is_some_and(|e| e == "svg") { "svg" } else { "png" };
            let to = available(&icons(), &slug, ext);
            let mut tmp = tempfile::NamedTempFile::new_in(icons())?;
            std::io::copy(&mut std::fs::File::open(src)?, &mut tmp)?;
            tmp.as_file().sync_all()?;
            tmp.persist_noclobber(&to)?;
            added.push(to.clone());
            Some(to)
        } else {
            old.and_then(|a| a.icon.clone())
        };
        let text = launcher_text(&p.original, &file, icon.as_deref(), &p.name, &p.id, &p.version);
        kit::atomic::write(&launcher, text)?;
        Ok(Installed { name: p.name.clone(), comment: p.comment.clone(), id: p.id.clone(),
            version: p.version.clone(), icon, file, launcher })
    })();
    let app = match result {
        Ok(app) => app,
        Err(e) => {
            for path in added { let _ = std::fs::remove_file(path); }
            return Err(e);
        }
    };
    if let Some(old) = old {
        if old.file != app.file && !apps.iter().any(|a| a != old && a.file == old.file) {
            let _ = std::fs::remove_file(&old.file);
        }
        if let Some(icon) = &old.icon && icon.parent() == Some(icons().as_path()) && old.icon != app.icon
            && !apps.iter().any(|a| a != old && a.icon == old.icon)
        {
            let _ = std::fs::remove_file(icon);
        }
    }
    Ok(app)
}

fn install_file(p: &Peek) -> std::io::Result<Installed> {
    use std::os::unix::fs::PermissionsExt;
    std::fs::create_dir_all(dir())?;
    let staged = if p.source.parent() == Some(dir().as_path()) && !p.source.is_symlink() {
        None
    } else {
        let mut tmp = tempfile::NamedTempFile::new_in(dir())?;
        std::io::copy(&mut std::fs::File::open(&p.source)?, &mut tmp)?;
        tmp.as_file().set_permissions(std::fs::Permissions::from_mode(0o755))?;
        tmp.as_file().sync_all()?;
        Some(Box::new(move |to: &Path| tmp.persist_noclobber(to).map(drop).map_err(|e| e.error)) as Publish)
    };
    if stamp(&p.source)? != p.stamp {
        return Err(std::io::Error::other("The file changed. Open it again."));
    }
    commit(p, staged)
}

pub async fn install(p: std::sync::Arc<Peek>) -> Result<Installed, String> {
    gio::spawn_blocking(move || install_file(&p)).await.map_err(|_| "Couldn't install the AppImage.")?.map_err(|e| e.to_string())
}

/// AppImages Digit installed whose file is still there.
pub fn list() -> Vec<Installed> {
    let Ok(entries) = std::fs::read_dir(launchers()) else { return Vec::new() };
    let mut out: Vec<Installed> = entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|e| e == "desktop"))
        .filter_map(|launcher| {
            let text = std::fs::read_to_string(&launcher).ok()?;
            let file = PathBuf::from(field(&text, KEY)?);
            file.is_file().then(|| Installed {
                id: field(&text, ID).unwrap_or_default(),
                version: field(&text, VERSION).unwrap_or_default(),
                name: field(&text, "Name").unwrap_or_else(|| name_of(&file)),
                comment: field(&text, "Comment").unwrap_or_default(),
                icon: field(&text, "Icon").map(PathBuf::from).filter(|p| p.is_absolute() && p.is_file()),
                file,
                launcher,
            })
        })
        .collect();
    out.sort_by_key(|i| i.name.to_lowercase());
    out
}

/// Removes the file, its launcher and its icon. Only paths Digit wrote are touched.
pub fn remove(app: &Installed) -> Result<(), String> {
    let _lock = lock().map_err(|e| e.to_string())?;
    if !managed(app) || !list().contains(app) {
        return Err("Refused: not an AppImage Digit installed".into());
    }
    std::fs::remove_file(&app.file).or_else(|e| if e.kind() == std::io::ErrorKind::NotFound { Ok(()) } else { Err(e) }).map_err(|e| e.to_string())?;
    let _ = std::fs::remove_file(&app.launcher);
    if let Some(icon) = &app.icon && icon.parent() == Some(icons().as_path()) {
        let _ = std::fs::remove_file(icon);
    }
    Ok(())
}

/// Starts an installed AppImage.
pub fn launch(app: &Installed) {
    if let Some(info) = gio_unix::DesktopAppInfo::from_filename(&app.launcher) {
        let _ = info.launch(&[], gio::AppLaunchContext::NONE);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_drop_versions_and_architectures() {
        assert_eq!(name_of(Path::new("/x/Foo-1.2.3-x86_64.AppImage")), "Foo");
        assert_eq!(name_of(Path::new("/x/Bar_Baz-v2.AppImage")), "Bar Baz");
        assert_eq!(name_of(Path::new("/x/Cool-App.AppImage")), "Cool App");
        assert_eq!(slug("Cool App! 2"), "cool-app-2");
        assert_eq!(slug("…"), "app");
    }

    #[test]
    fn launcher_points_at_the_installed_file_and_keeps_arguments() {
        let original = "[Desktop Entry]\nName=Foo\nExec=AppRun --flag %U\nTryExec=AppRun\nIcon=foo\nDBusActivatable=true\nX-AppImage-Version=1\n\n[Desktop Action New]\nName=New\nExec=AppRun --new\n";
        let text = launcher_text(original, Path::new("/home/u/Applications/Foo.AppImage"), Some(Path::new("/i/foo.png")), "Foo", "org.foo", "1");
        assert_eq!(field(&text, ID).as_deref(), Some("org.foo"));
        assert_eq!(field(&text, VERSION).as_deref(), Some("1"));
        assert_eq!(field(&text, "Exec").as_deref(), Some("\"/home/u/Applications/Foo.AppImage\" --flag %U"));
        assert_eq!(field(&text, "TryExec").as_deref(), Some("/home/u/Applications/Foo.AppImage"));
        assert_eq!(field(&text, "Icon").as_deref(), Some("/i/foo.png"));
        assert_eq!(field(&text, KEY).as_deref(), Some("/home/u/Applications/Foo.AppImage"));
        assert!(!text.contains("DBusActivatable") && !text.contains("X-AppImage-Version"));
        // Actions keep their own Exec, under their own group.
        assert!(text.contains("[Desktop Action New]\nName=New\nExec=AppRun --new"));
    }

    #[test]
    fn a_missing_launcher_gets_a_plain_one() {
        let text = launcher_text("", Path::new("/a/B.AppImage"), None, "B", "b", "");
        assert_eq!(field(&text, "Name").as_deref(), Some("B"));
        assert_eq!(field(&text, "Exec").as_deref(), Some("\"/a/B.AppImage\" %U"));
        assert_eq!(field(&text, "Type").as_deref(), Some("Application"));
    }

    #[test]
    fn versions_ignore_architecture_and_order_prereleases() {
        assert_eq!(file_version(Path::new("Foo-x86_64.AppImage")), None);
        assert_eq!(file_version(Path::new("Foo-v1.10-rc.1-x86_64.AppImage")).as_deref(), Some("v1.10-rc.1"));
        assert!(version("1.10") > version("1.9.9"));
        assert!(version("v1.10-rc.1") < version("1.10"));
        assert_eq!(version("stable"), None);
    }

    #[test]
    fn icons_resolve_inside_the_bundle_only() {
        use std::os::unix::fs::symlink;
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("root");
        let theme = root.join("usr/share/icons/hicolor");
        for size in [32, 512] {
            let folder = theme.join(format!("{size}x{size}/apps"));
            std::fs::create_dir_all(&folder).unwrap();
            std::fs::write(folder.join("foo.png"), b"icon").unwrap();
        }
        let icon = theme.join("512x512/apps/foo.png");
        assert_eq!(pick_icon(&root, Some("foo.png")), Some(icon.clone()));
        symlink("usr/share/icons/hicolor/512x512/apps/foo.png", root.join(".DirIcon")).unwrap();
        assert_eq!(pick_icon(&root, None), Some(icon));
        std::fs::write(tmp.path().join("outside"), b"wrong").unwrap();
        symlink("../outside", root.join("bad.png")).unwrap();
        assert!(inside(&root, &root.join("bad.png")).is_none());
    }

    #[test]
    fn appimage_install_and_replace() {
        use std::{fs, process::Command};
        // GLib caches HOME and XDG paths. Set them only on a fresh child process.
        if std::env::var_os("DIGIT_TEST_APPIMAGE_HOME").is_none() {
            if ["mksquashfs", "unsquashfs"].iter().any(|cmd| glib::find_program_in_path(cmd).is_none()) { return; }
            let tmp = tempfile::tempdir().unwrap();
            let status = Command::new(std::env::current_exe().unwrap())
                .args(["--exact", "appimage::tests::appimage_install_and_replace"])
                .env("DIGIT_TEST_APPIMAGE_HOME", tmp.path()).env("HOME", tmp.path())
                .env("XDG_DATA_HOME", tmp.path().join("data")).status().unwrap();
            assert!(status.success());
            return;
        }
        let home = PathBuf::from(std::env::var_os("DIGIT_TEST_APPIMAGE_HOME").unwrap());
        assert_eq!(dir(), home.join("Applications"));
        assert_eq!(launchers(), home.join("data/applications"));
        let root = home.join("root");
        let target = "usr/share/icons/hicolor/512x512/apps/foo.png";
        fs::create_dir_all(root.join(target).parent().unwrap()).unwrap();
        fs::write(root.join(target), b"picture").unwrap();
        std::os::unix::fs::symlink(target, root.join("foo.png")).unwrap();
        let bundle = |name: &str, id: &str, ver: &str| {
            let image = home.join(name);
            let payload = home.join("payload");
            let desktop = if id.is_empty() { format!("editor-{ver}.desktop") } else { "foo.desktop".into() };
            fs::write(root.join(&desktop), format!("[Desktop Entry]\nName=Foo\nType=Application\nExec=foo\nIcon=foo\nX-AppImage-Id={id}\nX-AppImage-Version={ver}\n")).unwrap();
            assert!(Command::new("mksquashfs").arg(&root).arg(&payload).args(["-noappend", "-quiet", "-no-progress", "-processors", "1"]).status().unwrap().success());
            fs::remove_file(root.join(desktop)).unwrap();
            let mut bytes = vec![0; 64];
            bytes[..6].copy_from_slice(b"\x7fELF\x02\x01");
            bytes[8..11].copy_from_slice(b"AI\x02");
            bytes[40] = 64;
            bytes.extend(fs::read(payload).unwrap());
            fs::write(&image, bytes).unwrap();
            image
        };
        let editor = bundle("Editor-1.0.AppImage", "", "1.0");
        let installed = install_file(&preview(&editor).unwrap()).unwrap();
        let update = bundle("Editor-2.0.AppImage", "", "2.0");
        assert_eq!(preview(&update).unwrap().action(), "Update");
        // A launcher written before versioned desktop filenames were normalized.
        let text = std::fs::read_to_string(&installed.launcher).unwrap();
        fs::write(&installed.launcher, text.replace(&format!("{ID}=editor"), &format!("{ID}=editor-1.0"))).unwrap();
        let plan = preview(&update).unwrap();
        assert_eq!(plan.action(), "Update");
        remove(&install_file(&plan).unwrap()).unwrap();
        let source = bundle("Foo.AppImage", "foo", "1.9");
        let first = preview(&source).unwrap();
        assert_eq!(first.action(), "Install");
        assert_eq!(fs::read(first.icon.as_ref().unwrap()).unwrap(), b"picture");
        let old = install_file(&first).unwrap();
        assert_eq!(preview(&source).unwrap().action(), "Reinstall");
        let same = preview(&old.file).unwrap();
        assert_eq!(same.action(), "Reinstall");
        assert_eq!(same.icon.as_ref().map(|i| fs::read(i).unwrap()), Some(b"picture".to_vec()));
        // Simulate an older Digit launcher, which did not retain either key.
        let original = launcher_text(&first.original, &old.file, old.icon.as_deref(), "Foo", "", "");
        fs::write(&old.launcher, &original).unwrap();
        let newer = bundle("Foo.AppImage", "foo", "1.10");
        let mut update = preview(&newer).unwrap();
        assert_eq!(update.action(), "Update");
        assert_eq!(update.old_version, "1.9");
        let icon = update.icon.take();
        update.icon = Some(home.join("missing.png"));
        assert!(install_file(&update).is_err());
        assert_eq!(fs::read_to_string(&old.launcher).unwrap(), original);
        assert_eq!(fs::read_dir(dir()).unwrap().count(), 1);
        assert!(old.file.is_file() && old.icon.as_ref().unwrap().is_file());
        update.icon = icon;
        let new = install_file(&update).unwrap();
        assert_eq!(new.launcher, old.launcher);
        assert!(!old.file.exists() && !old.icon.as_ref().unwrap().exists());
        assert_eq!(list(), vec![new.clone()]);
        assert!(remove(&old).is_err());
        assert!(new.launcher.exists());
        let older = bundle("Foo-1.AppImage", "foo", "1.0");
        let down = preview(&older).unwrap();
        assert_eq!(down.action(), "Downgrade");
        fs::write(&older, b"changed").unwrap();
        assert!(install_file(&down).is_err());
        assert_eq!(list(), vec![new.clone()]);
        let older = bundle("Foo-1.AppImage", "foo", "1.0");
        let downgraded = install_file(&preview(&older).unwrap()).unwrap();
        assert_eq!(downgraded.version, "1.0");
        assert!(!new.file.exists());
        let new = install_file(&preview(&downgraded.file).unwrap()).unwrap();
        assert_eq!(new.file, downgraded.file);
        assert_eq!(list(), vec![new.clone()]);
        let other = bundle("Foo.AppImage", "other", "2");
        let second = preview(&other).unwrap();
        assert_eq!(second.action(), "Install");
        assert_ne!(install_file(&second).unwrap().launcher, new.launcher);
        assert_eq!(list().len(), 2);
        let unknown = bundle("Foo.AppImage", "foo", "nightly");
        let reinstall = preview(&unknown).unwrap();
        assert_eq!(reinstall.action(), "Reinstall");
        fs::write(&new.file, b"replaced externally").unwrap();
        assert!(install_file(&reinstall).is_err());
        assert_eq!(fs::read(&new.file).unwrap(), b"replaced externally");
    }

    #[test]
    fn only_appimages_are_valid() {
        let dir = std::env::temp_dir().join(format!("digit-appimage-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("x.AppImage");
        std::fs::write(&p, b"#!/bin/sh\necho hi\n").unwrap();
        assert!(payload_offset(&p).is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
