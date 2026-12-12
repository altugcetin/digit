//! One-shot pkexec target. Never accept paths, rule text or command lines from the caller.
#[path = "../../../kit/src/receivers.rs"]
mod receivers;

use receivers::{MODELS, Model};
use std::fs;
use std::io::{self, Write};
use std::path::Path;
use std::process::Command;

fn request(args: &[String]) -> Option<(Model, bool)> {
    let [action, key] = args else { return None };
    let model = MODELS.iter().copied().find(|m| m.key() == key)?;
    match action.as_str() {
        "enable" => Some((model, true)),
        "disable" => Some((model, false)),
        _ => None,
    }
}

fn change(path: &Path, rule: &str, enable: bool) -> io::Result<()> {
    match fs::symlink_metadata(path) {
        Ok(meta) => {
            if !meta.is_file() || fs::read_to_string(path)? != rule {
                return Err(io::Error::other("Refusing to replace a custom rule"));
            }
            if !enable {
                fs::remove_file(path)?;
            }
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound && enable => {
            let temp = path.with_extension(format!("tmp-{}", std::process::id()));
            let mut file = fs::File::create_new(&temp)?;
            let result = file.write_all(rule.as_bytes()).and_then(|_| file.sync_all()).and_then(|_| fs::hard_link(&temp, path));
            fs::remove_file(temp)?;
            result?;
        }
        Err(e) => return Err(e),
    }
    Ok(())
}

fn udev(args: &[&str]) -> io::Result<()> {
    if Command::new("/usr/bin/udevadm").env_clear().args(args).status()?.success() {
        Ok(())
    } else {
        Err(io::Error::other("udevadm failed"))
    }
}

fn main() -> io::Result<()> {
    let args = std::env::args().skip(1).collect::<Vec<_>>();
    let (model, enable) = request(&args).ok_or_else(|| io::Error::other("Invalid device or action"))?;
    let nodes: Vec<_> = fs::read_dir("/sys/class/hidraw")?.flatten().map(|e| e.path())
        .filter(|p| fs::read_to_string(p.join("device/uevent")).is_ok_and(|s| model.matches(&s))).collect();
    if enable && nodes.is_empty() {
        return Err(io::Error::other("Receiver disconnected"));
    }
    change(Path::new(model.path()), model.rule(), enable)?;
    udev(&["control", "--reload-rules"])?;
    if enable {
        for node in nodes {
            udev(&["trigger", "--action=add", "--settle", node.to_str().unwrap()])?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_paths_extra_arguments_and_unknown_actions() {
        for args in [vec!["enable", "../foo"], vec!["install", "barracuda-x-chroma"], vec!["enable", "barracuda-x-chroma", "extra"]] {
            assert!(request(&args.into_iter().map(String::from).collect::<Vec<_>>()).is_none());
        }
    }

    #[test]
    fn changes_only_its_own_rule() {
        let dir = std::env::temp_dir().join(format!("digit-rule-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let file = dir.join("test.rules");
        change(&file, "rule", true).unwrap();
        assert!(change(&file, "different", false).is_err());
        assert!(change(&file, "different", true).is_err());
        assert_eq!(fs::read_to_string(&file).unwrap(), "rule");
        change(&file, "rule", false).unwrap();
        assert!(!file.exists());
        std::os::unix::fs::symlink("/dev/null", &file).unwrap();
        assert!(change(&file, "rule", true).is_err());
        fs::remove_file(file).unwrap();
        fs::remove_dir(dir).unwrap();
    }
}
