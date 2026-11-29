//! The mark at the top left of the menu bar: the distribution's, Digit's, or a picture of the
//! user's own. Settings copies the chosen picture next to the preferences, so moving or deleting
//! the original changes nothing, and the shell draws that copy.

use std::path::{Path, PathBuf};

/// Which mark: "distro", "digit" or "custom".
pub const KEY: &str = "menubar_logo";
/// Whether the user's own picture takes the bar's text color, like the other marks.
pub const TINT: &str = "menubar_logo_tint";
/// Changes with each picture chosen, so the shell hears of a new one when the choice itself
/// stays "custom".
pub const STAMP: &str = "menubar_logo_stamp";
/// Big enough for any logo; a larger file is almost surely not one.
pub const MAX_BYTES: u64 = 2 * 1024 * 1024;

const FORMATS: [&str; 2] = ["svg", "png"];

fn dir() -> PathBuf {
    gtk::glib::user_config_dir().join("digit")
}

/// The user's own picture, when one has been chosen.
pub fn file() -> Option<PathBuf> {
    FORMATS.iter().map(|ext| dir().join(format!("logo.{ext}"))).find(|p| p.is_file())
}

/// What a file holds, read from its first bytes rather than its name: "png", "svg" or neither.
pub fn kind(bytes: &[u8]) -> Option<&'static str> {
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        return Some("png");
    }
    // Editors can put long comments and metadata before the root element.
    let head = String::from_utf8_lossy(&bytes[..bytes.len().min(256 * 1024)]).to_ascii_lowercase();
    let head = head.trim_start_matches('\u{feff}').trim_start();
    (head.starts_with('<') && head.contains("<svg")).then_some("svg")
}

/// Takes `src` as the user's logo: an SVG or PNG of at most `MAX_BYTES`, copied in place of
/// the one before.
pub fn adopt(src: &Path) -> Result<PathBuf, String> {
    let size = std::fs::metadata(src).map_err(|e| e.to_string())?.len();
    if size > MAX_BYTES {
        return Err(format!("The picture is over {} MB. Choose a smaller one", MAX_BYTES / 1024 / 1024));
    }
    let bytes = std::fs::read(src).map_err(|e| e.to_string())?;
    let Some(ext) = kind(&bytes) else { return Err("Choose an SVG or PNG picture".into()) };
    // The old picture in the other format goes first: `file` would still find it.
    for other in FORMATS.iter().filter(|e| **e != ext) {
        match std::fs::remove_file(dir().join(format!("logo.{other}"))) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e.to_string()),
            _ => {}
        }
    }
    let dest = dir().join(format!("logo.{ext}"));
    crate::atomic::write(&dest, &bytes).map_err(|e| e.to_string())?;
    Ok(dest)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_logo_is_known_by_its_content_not_its_name() {
        assert_eq!(kind(b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR"), Some("png"));
        assert_eq!(kind(b"<?xml version=\"1.0\"?>\n<svg xmlns=\"http://www.w3.org/2000/svg\"/>"), Some("svg"));
        assert_eq!(kind(b"\xef\xbb\xbf  <svg viewBox=\"0 0 1 1\"></svg>"), Some("svg"));
        assert_eq!(kind(b"\xff\xd8\xff\xe0 JFIF"), None, "JPEG has no transparency to sit on the bar");
        assert_eq!(kind(b"just some <svg> words"), None);
        let long = format!("<?xml version=\"1.0\"?>\n<!-- {} -->\n<svg/>", "x".repeat(8000));
        assert_eq!(kind(long.as_bytes()), Some("svg"), "a long comment before the root is fine");
    }
}
