//! Extracting archives, and asking for the password of one that has it.

use crate::ops::{self, Plan, Secret};
use gtk::{gio, glib, prelude::*};
use std::collections::VecDeque;
use std::path::{Path, PathBuf};

/// The command that extracts the archive `name` at `path` into `out`, and whether `out` has to
/// be there already; or why nothing can. Only 7-Zip is given passwords: unzip and bsdtar take
/// them from a terminal, or in their arguments for everyone to see.
fn command(name: &str, path: &str, out: &str, locked: bool, has: impl Fn(&str) -> bool) -> Result<(Vec<String>, bool), &'static str> {
    let argv = |words: &[&str]| words.iter().map(|w| w.to_string()).collect::<Vec<_>>();
    let into = format!("-o{out}");
    let seven = argv(&["7z", "x", "-bd", "-y", &into, "--", path]);
    if tarball(name) {
        if has("tar") { Ok((argv(&["tar", "-x", "-f", path, "-C", out]), true)) } else { Err("tar isn't installed") }
    } else if locked {
        Ok((seven, false))
    } else if name.to_lowercase().ends_with(".zip") && has("unzip") {
        Ok((argv(&["unzip", "-q", "-n", path, "-d", out]), false))
    } else if has("7z") {
        Ok((seven, false))
    } else {
        Err("No tool can open this archive (install 7-Zip)")
    }
}

fn jail(argv: Vec<String>, archive: &Path, out: Option<&Path>) -> Option<Vec<String>> {
    let exe = std::fs::canonicalize(glib::find_program_in_path(argv.first()?)?).ok()?;
    let dir = archive.parent()?;
    let mut jail: Vec<String> = ["bwrap", "--ro-bind", "/usr", "/usr", "--ro-bind", "/etc", "/etc", "--proc", "/proc", "--dev", "/dev", "--tmpfs", "/tmp"].map(String::from).to_vec();
    for top in ["/lib", "/lib64", "/bin", "/sbin"] {
        match std::fs::read_link(top) {
            Ok(t) => jail.extend(["--symlink".into(), t.to_string_lossy().into_owned(), top.into()]),
            Err(_) if Path::new(top).is_dir() => jail.extend(["--ro-bind", top, top].map(String::from)),
            Err(_) => {}
        }
    }
    let home = if exe.starts_with("/nix") { Some(Path::new("/nix")) } else if exe.starts_with("/usr") { None } else { exe.parent() };
    let mut bind = |how: &str, path: &Path| jail.extend([how.into(), path.to_string_lossy().into_owned(), path.to_string_lossy().into_owned()]);
    if let Some(home) = home {
        bind("--ro-bind", home);
    }
    bind("--ro-bind", dir);
    if let Some(out) = out {
        bind("--bind", out);
    }
    jail.extend(["--chdir".into(), dir.to_string_lossy().into_owned()]);
    jail.extend(["--unshare-all", "--die-with-parent", "--new-session", "--clearenv", "--setenv", "PATH", "/usr/bin:/bin", "--setenv", "LANG", "C.UTF-8", "--setenv", "HOME", "/tmp", "--"].map(String::from));
    jail.push(exe.to_string_lossy().into_owned());
    jail.extend(argv.into_iter().skip(1));
    Some(jail)
}

fn guarded(argv: Vec<String>, archive: &Path, out: &Path, has: impl Fn(&str) -> bool) -> Result<Vec<String>, &'static str> {
    if has("bwrap") {
        jail(argv, archive, Some(out)).ok_or("Couldn't start the extractor")
    } else if argv.first().is_some_and(|a| a == "7z") {
        Err("Extracting this needs bubblewrap (install bubblewrap)")
    } else {
        Ok(argv)
    }
}

fn tarball(name: &str) -> bool {
    let lower = name.to_lowercase();
    lower.contains(".tar") || [".tgz", ".txz", ".tbz2"].iter().any(|e| lower.ends_with(e))
}

/// Whether 7-Zip says the archive, or something in it, needs a password.
fn locked(path: &Path) -> bool {
    let list = ["7z", "l", "-slt", "--"].map(String::from).into_iter().chain([path.to_string_lossy().into_owned()]).collect();
    let Some(argv) = jail(list, path, None) else { return false };
    let mut cmd = std::process::Command::new(&argv[0]);
    cmd.args(&argv[1..]).stdin(std::process::Stdio::null()).stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::null());
    ops::detach(&mut cmd);
    let Ok(mut child) = cmd.spawn() else { return false };
    let found = child.stdout.take().is_some_and(says_locked);
    // A long list is cut short once it has said so.
    let _ = child.kill();
    let _ = child.wait();
    found
}

/// Reads 7-Zip's list. A list that itself needs the password is only a question for it.
fn says_locked(list: impl std::io::Read) -> bool {
    use std::io::BufRead;
    std::io::BufReader::new(list).split(b'\n').map_while(Result::ok).any(|l| l.starts_with(b"Encrypted = +") || l.starts_with(b"Enter password"))
}

struct Archive {
    path: PathBuf,
    dir: PathBuf,
    name: String,
}

pub fn extract(files: Vec<gio::File>) {
    let archives = files.into_iter().filter_map(|f| {
        let (path, dir) = (f.path()?, f.parent()?.path()?);
        Some(Archive { name: path.file_name()?.to_string_lossy().into_owned(), path, dir })
    });
    glib::spawn_future_local(next(archives.collect()));
}

/// Starts each archive's job. One that needs a password asks for it, and the rest go on once
/// that is answered.
async fn next(mut queue: VecDeque<Archive>) {
    while let Some(a) = queue.pop_front() {
        let path = a.path.clone();
        let check = !tarball(&a.name) && ["7z", "bwrap"].iter().all(|p| glib::find_program_in_path(p).is_some());
        if check && gio::spawn_blocking(move || locked(&path)).await.unwrap_or(false) {
            ask(a, false, move || {
                glib::spawn_future_local(next(queue));
            });
            return;
        }
        start(a, None);
    }
}

fn start(a: Archive, password: Option<Secret>) {
    // Keep the final name free even when the archive contains a folder of that name.
    let Some(stage) = glib::mkdtemp_full(a.dir.join(".digit-extract-XXXXXX"), 0o777) else {
        return crate::toast("Couldn't create the folder");
    };
    let (path, into) = (a.path.to_string_lossy(), stage.to_string_lossy());
    let has = |bin: &str| glib::find_program_in_path(bin).is_some();
    let argv = match command(&a.name, &path, &into, password.is_some(), has).and_then(|(argv, _)| guarded(argv, &a.path, &stage, has)) {
        Ok(argv) => argv,
        Err(why) => {
            let _ = std::fs::remove_dir(stage);
            return crate::toast(why);
        }
    };
    let plan = Plan::Extract { argv, dir: a.dir.clone(), stage, name: ops::split_ext(&a.name).0 };
    match password {
        None => ops::run("Extracting", plan),
        Some(password) => ops::run_unlocking("Extracting", plan, password, move |wrong| {
            if wrong {
                ask(a, true, || {});
            }
        }),
    }
}

/// Publish just the sole entry when possible. Never replace a sibling, even
/// if another extraction finishes between choosing a name and renaming.
pub(super) fn finish(dir: &Path, stage: &Path, name: &str) -> std::io::Result<PathBuf> {
    use rustix::fs::{CWD, RenameFlags, renameat_with};
    let parent = gio::File::for_path(dir);
    let dest = ops::unique(&parent, name).path().ok_or_else(|| std::io::Error::other("Missing destination"))?;
    let mut entries = std::fs::read_dir(stage)?;
    if let (Some(Ok(only)), None) = (entries.next(), entries.next()) {
        let dest = if only.file_name() == name { dest.clone() } else { dir.join(only.file_name()) };
        if renameat_with(CWD, only.path(), CWD, &dest, RenameFlags::NOREPLACE).is_ok() {
            let _ = std::fs::remove_dir(stage);
            return Ok(dest);
        }
    }
    renameat_with(CWD, stage, CWD, &dest, RenameFlags::NOREPLACE)?;
    Ok(dest)
}

/// Asks for the archive's password and extracts it; `done` runs once that is answered.
fn ask(a: Archive, again: bool, done: impl FnOnce() + 'static) {
    let detail = if again { "That password didn't work. Type it again." } else { "It's protected. Type its password to extract it." };
    let (w, body, buttons) = ops::dialog(&format!("Extract “{}”", a.name), detail);
    let entry = gtk::PasswordEntry::new();
    entry.add_css_class("search");
    entry.set_show_peek_icon(true);
    body.append(&entry);
    let cancel = kit::ui::button("Cancel", "");
    let ok = kit::ui::button("Extract", "accent");
    ok.set_sensitive(false);
    buttons.append(&cancel);
    buttons.append(&ok);
    let ww = w.clone();
    cancel.connect_clicked(move |_| ww.close());
    let button = ok.clone();
    entry.connect_changed(move |e| button.set_sensitive(!e.text().is_empty()));
    let (archive, done) = (std::cell::RefCell::new(Some(a)), std::cell::RefCell::new(Some(done)));
    w.connect_close_request(move |_| {
        if let Some(done) = done.take() {
            done();
        }
        glib::Propagation::Proceed
    });
    let (ww, typed) = (w.clone(), entry.clone());
    let commit = std::rc::Rc::new(move || {
        let text = typed.text();
        if text.is_empty() {
            return;
        }
        if let Some(a) = archive.take() {
            start(a, Some(Secret::new(&text)));
        }
        typed.set_text("");
        ww.close();
    });
    let c = commit.clone();
    ok.connect_clicked(move |_| c());
    entry.connect_activate(move |_| commit());
    w.present();
    // After the sheet has put the focus on its first control.
    glib::idle_add_local_once(move || {
        entry.grab_focus();
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_seven_zip_is_given_a_password() {
        let run = |name: &str, locked: bool, tools: &[&str]| command(name, "/d/a", "/d/o", locked, |b| tools.contains(&b)).map(|(argv, make)| (argv[0].clone(), make));
        assert_eq!(run("a.zip", false, &["unzip", "7z"]), Ok(("unzip".into(), false)));
        assert_eq!(run("a.zip", true, &["unzip", "7z"]), Ok(("7z".into(), false)));
        assert_eq!(run("a.ZIP", false, &["7z"]), Ok(("7z".into(), false)));
        assert_eq!(run("a.tar.gz", false, &["tar", "7z"]), Ok(("tar".into(), true)));
        assert_eq!(run("a.tgz", false, &["7z"]), Err("tar isn't installed"));
        assert!(run("a.rar", false, &["unzip", "tar"]).is_err());
        assert!(!command("a.7z", "/d/a", "/d/o", true, |_| true).unwrap().0.iter().any(|w| w.starts_with("-p")));
    }

    #[test]
    fn seven_zip_never_runs_outside_the_sandbox() {
        let argv = |w: &[&str]| w.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let (a, o) = (Path::new("/d/a.7z"), Path::new("/d/a"));
        assert_eq!(guarded(argv(&["7z", "x"]), a, o, |b| b != "bwrap"), Err("Extracting this needs bubblewrap (install bubblewrap)"));
        assert_eq!(guarded(argv(&["unzip", "-q"]), a, o, |b| b != "bwrap"), Ok(argv(&["unzip", "-q"])));
        if glib::find_program_in_path("bwrap").is_some() && glib::find_program_in_path("tar").is_some() {
            let jailed = guarded(argv(&["tar", "-x"]), a, o, |_| true).unwrap();
            assert_eq!(jailed[0], "bwrap");
            assert!(jailed.windows(3).any(|w| w == ["--bind", "/d/a", "/d/a"]) && jailed.windows(3).any(|w| w == ["--ro-bind", "/d", "/d"]));
            assert_eq!(jailed.last().map(String::as_str), Some("-x"));
        }
    }

    #[test]
    fn an_extractor_writes_only_into_its_own_folder() {
        if glib::find_program_in_path("bwrap").is_none() {
            return;
        }
        let root = std::env::temp_dir().join(format!("digit-jail-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let (dir, aside) = (root.join("downloads"), root.join("home"));
        let out = dir.join("a");
        for d in [&out, &aside] {
            std::fs::create_dir_all(d).unwrap();
        }
        std::fs::write(dir.join("a.zip"), "zip").unwrap();
        let script = format!("cat a.zip > a/inside; echo x > outside; echo x > {0}/escaped; ln -s {0} a/link; echo x > a/link/through", aside.display());
        let argv = jail(["sh", "-c", &script].map(String::from).to_vec(), &dir.join("a.zip"), Some(&out)).unwrap();
        let _ = std::process::Command::new(&argv[0]).args(&argv[1..]).stderr(std::process::Stdio::null()).status().unwrap();
        assert_eq!(std::fs::read_to_string(out.join("inside")).unwrap(), "zip");
        assert!(!dir.join("outside").exists());
        assert!(!aside.join("escaped").exists() && !aside.join("through").exists());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn tarballs_and_zips_still_extract_inside_the_sandbox() {
        if ["bwrap", "tar", "zip", "unzip"].iter().any(|p| glib::find_program_in_path(p).is_none()) {
            return;
        }
        let dir = std::env::temp_dir().join(format!("digit-jailed-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("a.txt"), "hello").unwrap();
        let quiet = || std::process::Stdio::null();
        assert!(std::process::Command::new("tar").args(["-czf", "t.tar.gz", "a.txt"]).current_dir(&dir).status().unwrap().success());
        assert!(std::process::Command::new("zip").args(["-q", "z.zip", "a.txt"]).current_dir(&dir).stdout(quiet()).status().unwrap().success());
        for name in ["t.tar.gz", "z.zip"] {
            let (archive, out) = (dir.join(name), dir.join(format!("{name}.out")));
            std::fs::create_dir_all(&out).unwrap();
            let has = |b: &str| glib::find_program_in_path(b).is_some();
            let (argv, _) = command(name, &archive.to_string_lossy(), &out.to_string_lossy(), false, has).unwrap();
            let argv = guarded(argv, &archive, &out, has).unwrap();
            assert_eq!(argv[0], "bwrap");
            assert!(std::process::Command::new(&argv[0]).args(&argv[1..]).current_dir(&dir).status().unwrap().success(), "{name}");
            assert_eq!(std::fs::read_to_string(out.join("a.txt")).unwrap(), "hello", "{name}");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_list_says_whether_a_password_is_needed() {
        assert!(says_locked(&b"Path = a.txt\nEncrypted = -\nPath = b.txt\nEncrypted = +\n"[..]));
        assert!(says_locked(&b"\nListing archive: a.7z\n\nEnter password:"[..]));
        assert!(!says_locked(&b"Path = Encrypted = +\nEncrypted = -\n"[..]));
        assert!(!says_locked(&b""[..]));
    }

    #[test]
    fn a_protected_archive_opens_with_its_password_and_leaves_nothing_behind_without_it() {
        if glib::find_program_in_path("7z").is_none() {
            return;
        }
        let dir = std::env::temp_dir().join(format!("digit-unpack-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("a.txt"), "hello").unwrap();
        let quiet = || std::process::Stdio::null();
        for (name, password, extra) in [("open.zip", "", &["-tzip"][..]), ("old.zip", "pass word", &["-tzip"]), ("aes.zip", "pass word", &["-tzip", "-mem=AES256"]), ("body.7z", "paß word", &[]), ("names.7z", "paß word", &["-mhe=on"])] {
            assert!(std::process::Command::new("7z").args(["a", "-bd", "-y"]).args(extra).args((!password.is_empty()).then(|| format!("-p{password}"))).args([name, "a.txt"]).current_dir(&dir).stdout(quiet()).stderr(quiet()).status().unwrap().success());
            assert_eq!(locked(&dir.join(name)), !password.is_empty(), "{name}");
            if password.is_empty() {
                continue;
            }
            let out = dir.join(format!("{name}.out"));
            let (argv, _) = command(name, &dir.join(name).to_string_lossy(), &out.to_string_lossy(), true, |_| true).unwrap();
            let go = |password: &str| ops::unlocked(Plan::Run(argv.clone(), dir.clone(), Some(out.clone())), Secret::new(password));
            assert_eq!(go("wrong"), (true, 0), "{name}");
            assert!(!out.exists(), "{name}");
            assert_eq!(go(password), (false, 0), "{name}");
            assert_eq!(std::fs::read_to_string(out.join("a.txt")).unwrap(), "hello", "{name}");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}
