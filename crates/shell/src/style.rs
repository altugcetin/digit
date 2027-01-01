//! Keeps themes off the shell. A theme is for apps, and the one in the user's gtk.css outranks
//! any CSS an app adds the usual way: it could paint over the see-through windows, or turn the
//! lock screen's icons into words. So the shell's CSS goes above it, over a reset that leaves
//! nothing of a theme in the shell's windows.

use gtk::gdk;
use kit::style::SHELL;

/// Where every stylesheet of the shell goes: over the reset, under `kit::style`'s icon font.
pub const SHEET: u32 = SHELL + 1;

/// The classes of the shell's windows. A new window needs one of them.
const WINDOWS: [&str; 5] = ["digit", "digit-wallpaper", "digit-lock", "digit-auth", "device-support"];

/// How deep the reset reaches into a window: the deepest widget is the choice in the password
/// dialog's dropdown, nine down.
const DEPTH: usize = 12;

const BASE: &str = "window.digit { background: transparent; color: white; } window.digit-wallpaper { background: black; }";

/// Everything in the shell's windows but popovers: a text field's menu and a dropdown's list are
/// GTK's own, which the theme draws as a whole.
fn reset() -> String {
    let all: Vec<String> = WINDOWS.iter().flat_map(|name| (0..=DEPTH).map(move |n| format!("window.{name}{}", " > :not(popover)".repeat(n)))).collect();
    format!("{} {{ all: unset; }}", all.join(", "))
}

pub fn install(display: &gdk::Display) {
    for (css, priority) in [(reset().as_str(), SHELL), (BASE, SHEET)] {
        let provider = gtk::CssProvider::new();
        provider.load_from_string(css);
        gtk::style_context_add_provider_for_display(display, &provider, priority);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gtk::prelude::*;

    const CASE: &str = "style::tests::a_users_theme_leaves_the_shells_windows_alone";
    const THEME: &str = "window, .background { background: #242424; color: lime; padding: 9px; border: 3px solid red; } \
        * { letter-spacing: 3px; } box { border-spacing: 30px; } \
        button, entry, entry > text, label { color: lime; min-height: 70px; min-width: 300px; padding: 20px; margin: 9px; font-size: 40px; }";

    /// The size and text colour of every widget in a window of each kind, popovers left out.
    fn looks() -> Vec<(String, i32, i32, String)> {
        fn walk(w: &gtk::Widget, out: &mut Vec<(String, i32, i32, String)>) {
            if w.is::<gtk::Popover>() { return; }
            let size = |o| w.measure(o, -1).1;
            out.push((w.css_name().to_string(), size(gtk::Orientation::Horizontal), size(gtk::Orientation::Vertical), w.color().to_string()));
            let mut child = w.first_child();
            while let Some(c) = child {
                walk(&c, out);
                child = c.next_sibling();
            }
        }
        let mut out = Vec::new();
        for name in WINDOWS {
            let window = gtk::Window::new();
            window.add_css_class(name);
            let column = gtk::Box::new(gtk::Orientation::Vertical, 0);
            column.append(&gtk::Entry::new());
            column.append(&gtk::Button::with_label("Cancel"));
            column.append(&gtk::DropDown::from_strings(&["root", "user"]));
            window.set_child(Some(&column));
            walk(column.upcast_ref(), &mut out);
            window.destroy();
        }
        out
    }

    #[test]
    fn a_users_theme_leaves_the_shells_windows_alone() {
        // GTK stays on the thread that started it, so the test gets a process of its own.
        if std::env::var_os("DIGIT_STYLE_TEST").is_none() {
            let out = std::process::Command::new(std::env::current_exe().unwrap()).args(["--exact", CASE, "--nocapture"]).env("DIGIT_STYLE_TEST", "1").output().unwrap();
            assert!(out.status.success(), "{}\n{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
            return;
        }
        if gtk::init().is_err() { return; }
        let display = gdk::Display::default().unwrap();
        let theme = gtk::CssProvider::new();
        theme.load_from_string(THEME);
        let themed = |on: bool| if on { gtk::style_context_add_provider_for_display(&display, &theme, gtk::STYLE_PROVIDER_PRIORITY_USER) } else { gtk::style_context_remove_provider_for_display(&display, &theme) };
        let bare = looks();
        themed(true);
        assert_ne!(looks(), bare, "the theme here changes nothing, so the test would prove nothing");
        themed(false);
        install(&display);
        let own = looks();
        themed(true);
        for (now, own) in looks().into_iter().zip(own) {
            assert_eq!(now, own);
        }
    }
}
