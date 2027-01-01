//! What the shell and Files both know about downloads.

use gtk::glib;
use std::path::{Path, PathBuf};

/// Where Files shows the Download Center.
pub const CENTER: &str = "digit-downloads:///";

/// The folder browsers download to.
pub fn folder() -> PathBuf {
    glib::user_special_dir(glib::UserDirectory::Downloads).filter(|d| *d != glib::home_dir()).unwrap_or_else(|| glib::home_dir().join("Downloads"))
}

/// Whether a browser is still writing `path`, or left it behind.
pub fn unfinished(path: &Path) -> bool {
    path.extension().is_some_and(|e| e == "crdownload" || e == "part")
}

/// The name an unfinished file will have. Firefox puts eight letters before the extension
/// ("a.Xy12Ab_9.zip.part") and keeps an empty "a.zip" beside it.
pub fn final_name(path: &Path, exists: impl Fn(&Path) -> bool) -> String {
    let stem = path.file_stem().unwrap_or_default().to_string_lossy().into_owned();
    if stem.strip_prefix("Unconfirmed ").is_some_and(|n| n.bytes().all(|b| b.is_ascii_digit())) {
        return "Download".into();
    }
    let parts: Vec<&str> = stem.split('.').collect();
    for i in (1..parts.len()).rev().filter(|i| parts[*i].chars().count() == 8) {
        let name = [&parts[..i], &parts[i + 1..]].concat().join(".");
        if exists(&path.with_file_name(&name)) {
            return name;
        }
    }
    stem
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unfinished_files_have_the_name_they_will_get() {
        let name = |p: &str, there: &str| final_name(Path::new(p), |q| q == Path::new(there));
        assert_eq!(name("/d/a.tar.Xy12Ab_9.gz.part", "/d/a.tar.gz"), "a.tar.gz");
        assert_eq!(name("/d/holidays.12345678.zip.part", ""), "holidays.12345678.zip");
        assert_eq!(name("/d/Unconfirmed 1234.crdownload", ""), "Download");
        assert_eq!(name("/d/a.zip.crdownload", ""), "a.zip");
    }
}
