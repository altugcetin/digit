//! Keep the actual sandbox and its confinement test runnable without GTK on a Linux host.
use std::path::{Path, PathBuf};

pub(crate) fn build(argv: Vec<String>, exe: PathBuf, archive: &Path, out: Option<&Path>) -> Option<Vec<String>> {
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_extractor_writes_only_into_its_own_folder() {
        if std::env::var_os("CI").is_none() && std::process::Command::new("bwrap").arg("--version").output().is_err() {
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
        let argv = build(["sh", "-c", &script].map(String::from).to_vec(), std::fs::canonicalize("/bin/sh").unwrap(), &dir.join("a.zip"), Some(&out)).unwrap();
        // The negative writes should fail. Keep stderr if the sandbox itself could not start.
        let result = std::process::Command::new(&argv[0]).args(&argv[1..]).output().unwrap();
        let errors = String::from_utf8_lossy(&result.stderr);
        assert_eq!(std::fs::read_to_string(out.join("inside")).as_deref().ok(), Some("zip"), "{errors}");
        assert!(!dir.join("outside").exists());
        assert!(!aside.join("escaped").exists() && !aside.join("through").exists());
        let _ = std::fs::remove_dir_all(&root);
    }
}
