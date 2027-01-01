//! Thumbnails of files, as Files and the desktop show them: from the cache every app shares
//! (freedesktop.org's), or made for it, pictures here and the rest by the thumbnailers installed,
//! each in a sandbox of its own.

use gtk::{gdk, glib};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

struct Thumbnailer {
    exec: Vec<String>,
    mimes: Vec<String>,
}

fn thumbnailers() -> &'static Vec<Thumbnailer> {
    static ALL: OnceLock<Vec<Thumbnailer>> = OnceLock::new();
    ALL.get_or_init(|| {
        let mut out = Vec::new();
        if glib::find_program_in_path("bwrap").is_none() {
            return out;
        }
        let mut dirs = vec![glib::user_data_dir().join("thumbnailers")];
        dirs.extend(glib::system_data_dirs().iter().map(|d| d.join("thumbnailers")));
        for d in dirs {
            let Ok(read) = std::fs::read_dir(&d) else { continue };
            for e in read.flatten() {
                let kf = glib::KeyFile::new();
                if kf.load_from_file(e.path(), glib::KeyFileFlags::NONE).is_err() {
                    continue;
                }
                let g = "Thumbnailer Entry";
                let (Ok(exec), Ok(mimes)) = (kf.string(g, "Exec"), kf.string_list(g, "MimeType")) else { continue };
                if let Ok(t) = kf.string(g, "TryExec") {
                    if glib::find_program_in_path(t.as_str()).is_none() {
                        continue;
                    }
                }
                let Ok(argv) = glib::shell_parse_argv(exec.as_str()) else { continue };
                let argv: Vec<String> = argv.iter().map(|a| a.to_string_lossy().into_owned()).collect();
                if argv.first().is_none_or(|b| glib::find_program_in_path(b).is_none()) {
                    continue;
                }
                out.push(Thumbnailer { exec: argv, mimes: mimes.iter().map(|m| m.to_string()).collect() });
            }
        }
        // Videos have a picture without a thumbnailer for them too, where FFmpeg is there.
        const VIDEOS: [&str; 12] = [
            "video/mp4", "video/x-matroska", "video/matroska", "video/webm", "video/quicktime", "video/x-msvideo", "video/vnd.avi", "video/mpeg", "video/mp2t", "video/ogg", "video/3gpp", "video/x-ms-wmv",
        ];
        let left: Vec<String> = VIDEOS.iter().filter(|v| !out.iter().any(|t: &Thumbnailer| t.mimes.iter().any(|m| m == *v))).map(|v| v.to_string()).collect();
        if !left.is_empty() && glib::find_program_in_path("ffmpeg").is_some() {
            let exec = ["ffmpeg", "-v", "error", "-i", "%i", "-vf", "thumbnail,scale=%s:%s:force_original_aspect_ratio=decrease", "-frames:v", "1", "%o"];
            out.push(Thumbnailer { exec: exec.iter().map(|a| a.to_string()).collect(), mimes: left });
        }
        out
    })
}

/// Whether a file of the type `ct` can have a picture of its own.
pub fn wanted(ct: &str) -> bool {
    ct.starts_with("image/") || thumbnailers().iter().any(|t| t.mimes.iter().any(|m| m == ct))
}

/// Where thumbnails are kept, for every app alike: the `big` ones and the others.
pub fn cache_dir(big: bool) -> PathBuf {
    glib::user_cache_dir().join("thumbnails").join(if big { "large" } else { "normal" })
}

fn fresh(thumb: &Path, mtime: i64) -> bool {
    std::fs::metadata(thumb).ok().and_then(|m| m.modified().ok()).and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).is_some_and(|t| t.as_secs() as i64 >= mtime)
}

/// The thumbnail of the file at `uri`, from the shared cache or made now, and kept there. Takes
/// its time: for a worker.
pub fn make(uri: &str, path: Option<&Path>, ct: &str, mtime: i64, size: i64, big: bool) -> Option<gdk::Texture> {
    let md5 = glib::compute_checksum_for_string(glib::ChecksumType::Md5, uri)?.to_string();
    let n = if big { 256 } else { 128 };
    for (dir, ok) in [(cache_dir(big), true), (cache_dir(true), !big)] {
        let candidate = dir.join(format!("{md5}.png"));
        if ok && fresh(&candidate, mtime) {
            if let Ok(t) = gdk::Texture::from_filename(&candidate) {
                return Some(t);
            }
        }
    }
    let fail = glib::user_cache_dir().join("digit/files/fail").join(&md5);
    if fresh(&fail, mtime) {
        return None;
    }
    let dir = cache_dir(big);
    let _ = std::fs::create_dir_all(&dir);
    let _ = std::fs::set_permissions(&dir, std::os::unix::fs::PermissionsExt::from_mode(0o700));
    let out = dir.join(format!("{md5}.png"));
    // Its own, as the same file may be asked for twice at once.
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let tmp = dir.join(format!(".{md5}.{}.{}.tmp.png", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)));
    let made = match path {
        Some(p) if ct.starts_with("image/") && size < 96 * 1024 * 1024 => scale(p, n, uri, mtime, &tmp) || external(p, uri, ct, n, &tmp),
        Some(p) => external(p, uri, ct, n, &tmp),
        None => false,
    };
    if made && std::fs::rename(&tmp, &out).is_ok() {
        return gdk::Texture::from_filename(&out).ok();
    }
    let _ = std::fs::remove_file(&tmp);
    if let Some(d) = fail.parent() {
        let _ = std::fs::create_dir_all(d);
    }
    let _ = std::fs::write(&fail, b"");
    None
}

fn scale(path: &Path, n: i32, uri: &str, mtime: i64, out: &Path) -> bool {
    let Ok(pb) = gtk::gdk_pixbuf::Pixbuf::from_file_at_scale(path, n, n, true) else { return false };
    let pb = pb.apply_embedded_orientation().unwrap_or(pb);
    let m = mtime.to_string();
    pb.savev(out, "png", &[("tEXt::Thumb::URI", uri), ("tEXt::Thumb::MTime", m.as_str()), ("tEXt::Software", "Digit Files")]).is_ok()
}

fn external(path: &Path, uri: &str, ct: &str, n: i32, out: &Path) -> bool {
    let Some(t) = thumbnailers().iter().find(|t| t.mimes.iter().any(|m| m == ct)) else { return false };
    let Some(outdir) = out.parent() else { return false };
    let work = glib::user_cache_dir().join("digit/files/work").join(format!("{}-{}", std::process::id(), glib::random_int()));
    if std::fs::create_dir_all(&work).is_err() {
        return false;
    }
    let target = work.join("thumb.png");
    let input = path.to_string_lossy().into_owned();
    let size = n.to_string();
    let mut argv: Vec<String> = Vec::new();
    for a in &t.exec {
        argv.push(a.replace("%%", "\u{1}").replace("%i", &input).replace("%u", uri).replace("%o", &target.to_string_lossy()).replace("%s", &size).replace('\u{1}', "%"));
    }
    let mut cmd = std::process::Command::new("bwrap");
    cmd.args(["--ro-bind", "/usr", "/usr", "--ro-bind", "/etc", "/etc", "--proc", "/proc", "--dev", "/dev", "--tmpfs", "/tmp"]);
    for top in ["/lib", "/lib64", "/bin", "/sbin"] {
        match std::fs::read_link(top) {
            Ok(t) => {
                cmd.args(["--symlink", &t.to_string_lossy(), top]);
            }
            Err(_) if Path::new(top).is_dir() => {
                cmd.args(["--ro-bind", top, top]);
            }
            Err(_) => {}
        }
    }
    if Path::new("/var/cache/fontconfig").is_dir() {
        cmd.args(["--ro-bind", "/var/cache/fontconfig", "/var/cache/fontconfig"]);
    }
    let registry = glib::user_cache_dir().join("gstreamer-1.0/registry.x86_64.bin");
    if registry.is_file() {
        cmd.args(["--ro-bind", &registry.to_string_lossy(), "/tmp/gst-registry.bin", "--setenv", "GST_REGISTRY", "/tmp/gst-registry.bin", "--setenv", "GST_REGISTRY_UPDATE", "no"]);
    }
    cmd.args(["--ro-bind", &input, &input, "--bind", &work.to_string_lossy(), &work.to_string_lossy()]);
    cmd.args(["--unshare-all", "--die-with-parent", "--new-session", "--clearenv", "--setenv", "HOME", "/tmp", "--setenv", "PATH", "/usr/bin:/bin", "--setenv", "LANG", "C.UTF-8", "--"]);
    cmd.args(&argv);
    cmd.stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null());
    let ok = match cmd.spawn() {
        Ok(mut child) => {
            let start = Instant::now();
            loop {
                match child.try_wait() {
                    Ok(Some(s)) => break s.success(),
                    Ok(None) if start.elapsed() > Duration::from_secs(12) => {
                        let _ = child.kill();
                        let _ = child.wait();
                        break false;
                    }
                    Ok(None) => std::thread::sleep(Duration::from_millis(40)),
                    Err(_) => break false,
                }
            }
        }
        Err(_) => false,
    };
    let done = ok && target.is_file() && {
        match gtk::gdk_pixbuf::Pixbuf::from_file_at_scale(&target, n, n, true) {
            Ok(pb) => {
                let m = std::fs::metadata(path).ok().and_then(|m| m.modified().ok()).and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_secs()).unwrap_or(0).to_string();
                pb.savev(out, "png", &[("tEXt::Thumb::URI", uri), ("tEXt::Thumb::MTime", m.as_str()), ("tEXt::Software", "Digit Files")]).is_ok()
            }
            Err(_) => false,
        }
    };
    let _ = outdir;
    let _ = std::fs::remove_dir_all(&work);
    done
}
