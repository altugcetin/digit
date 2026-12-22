//! Plays the bundled sound once when the startup animation begins.

use gtk::{gio, glib};
use std::path::PathBuf;

const STARTUP: &[u8] = include_bytes!("../../../../data/sounds/startup.ogg");

/// The sound, set down where a player can read it. None when that fails: the animation is silent then.
pub fn ready() -> Option<PathBuf> {
    let path = glib::user_runtime_dir().join("digit-startup.ogg");
    kit::atomic::write(&path, STARTUP).inspect_err(|e| eprintln!("digit: no startup sound: {e}")).ok()?;
    Some(path)
}

/// Plays it with PipeWire's player, or PulseAudio's where that is missing.
pub fn play(path: &std::path::Path) {
    let players: [&[&str]; 2] = [&["pw-play", "--media-role=Notification", "--latency=20ms"], &["paplay", "--property=media.role=event", "--latency-msec=20"]];
    let flags = gio::SubprocessFlags::STDOUT_SILENCE | gio::SubprocessFlags::STDERR_SILENCE;
    for player in players {
        let argv: Vec<_> = player.iter().map(std::ffi::OsStr::new).chain([path.as_os_str()]).collect();
        if crate::child::spawn(&argv, flags).is_ok() { return; }
    }
    eprintln!("digit: no startup sound: neither pw-play nor paplay is there");
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_bundled_sound_is_an_ogg_file() {
        assert!(super::STARTUP.starts_with(b"OggS"));
    }
}
