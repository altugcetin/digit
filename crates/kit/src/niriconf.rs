//! digit's part of the niri config: ~/.config/digit/niri/digit/, included by one line in
//! config.kdl. It is the niri twin of `hyprconf`: the same shortcuts, Compositor settings and
//! Corners, written as KDL. Settings niri has no counterpart for (tiling layouts, sideways
//! workspaces, sliding windows) are left out.

use crate::hyprconf::{bin, fill, rounding, terminal, write_if_changed};
use crate::keybinds::{self, Act, Bind, Dir, Win};
use std::path::PathBuf;

const INIT: &str = include_str!("../../../data/niri/init.kdl");
const MAIN: &str = include_str!("../../../data/niri/config.kdl");
const BASE: &str = include_str!("../../../data/niri/digit-base.kdl");
const DECORATIONS: &str = include_str!("../../../data/niri/digit-decorations.kdl");
const RULES: &str = include_str!("../../../data/niri/digit-rules.kdl");
const AUTOSTART: &str = include_str!("../../../data/niri/digit-autostart.kdl");

pub fn niri() -> PathBuf {
    gtk::glib::user_config_dir().join("digit/niri")
}

pub fn dir() -> PathBuf {
    niri().join("digit")
}

/// Whether this is the niri with Digit session.
pub fn installed() -> bool {
    crate::setup::session::owns(crate::setup::Kind::Niri)
}

pub fn kdl_str(s: &str) -> String {
    let mut out = String::from("\"");
    for c in s.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            c if c.is_control() => out.push_str(&format!("\\u{{{:x}}}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// "SUPER + SHIFT + E" in niri's spelling, "Super+Shift+E".
pub fn keys(hypr: &str) -> String {
    hypr.split('+')
        .map(str::trim)
        .filter(|p| !p.is_empty())
        .map(|p| match p.to_ascii_uppercase().as_str() {
            "SUPER" => "Super".to_string(),
            "CTRL" | "CONTROL" => "Ctrl".into(),
            "ALT" => "Alt".into(),
            "SHIFT" => "Shift".into(),
            "MOUSE_DOWN" => "WheelScrollDown".into(),
            "MOUSE_UP" => "WheelScrollUp".into(),
            "GRAVE" => "grave".into(),
            _ if p.starts_with("XF86") || p.len() == 1 => p.to_string(),
            // Space, Return, Print, Left, Page_Up…: capitalized parts, as xkb spells them.
            up => up
                .split('_')
                .map(|w| {
                    let mut c = w.chars();
                    c.next().map(|f| f.to_string() + &c.as_str().to_ascii_lowercase()).unwrap_or_default()
                })
                .collect::<Vec<_>>()
                .join("_"),
        })
        .collect::<Vec<_>>()
        .join("+")
}

/// The niri action for a shortcut, or `None` where niri has nothing like it.
fn action(b: &Bind) -> Option<String> {
    let bin = bin();
    let spawn = |argv: Vec<String>| format!("spawn {};", argv.iter().map(|a| kdl_str(a)).collect::<Vec<_>>().join(" "));
    let program = |name: &str, rest: &str| {
        let mut argv = vec![bin.join(name).display().to_string()];
        argv.extend(rest.split_whitespace().map(str::to_string));
        argv
    };
    Some(match &b.act {
        // niri has no per-workspace layouts, and hides windows from sharing only by rule.
        Act::Ctl(args) if matches!(args.as_str(), "key workspace-layout" | "key hide-share" | "key show-desktop") => return None,
        Act::Ctl(args) => spawn(program("digitctl", args)),
        Act::Run(cmd) => {
            let (name, rest) = cmd.split_once(' ').unwrap_or((cmd, ""));
            spawn(program(name, rest))
        }
        Act::Shell(cmd) => spawn(vec!["sh".into(), "-c".into(), cmd.clone()]),
        Act::Terminal => spawn(terminal().split_whitespace().map(str::to_string).collect()),
        Act::Window(w) => match w {
            Win::Close => "close-window;".into(),
            Win::Float => "toggle-window-floating;".into(),
            Win::Maximize => "maximize-column;".into(),
            Win::Fullscreen => "fullscreen-window;".into(),
            Win::Focus(Dir::Left) => "focus-column-or-monitor-left;".into(),
            Win::Focus(Dir::Right) => "focus-column-or-monitor-right;".into(),
            Win::Focus(Dir::Up) => "focus-window-or-workspace-up;".into(),
            Win::Focus(Dir::Down) => "focus-window-or-workspace-down;".into(),
            Win::StepWindow(i) if *i > 0 => "focus-window-down-or-column-right;".into(),
            Win::StepWindow(_) => "focus-window-up-or-column-left;".into(),
            // At the edge of the screen a move carries on to the next monitor or workspace.
            Win::Move(Dir::Left) => "move-column-left-or-to-monitor-left;".into(),
            Win::Move(Dir::Right) => "move-column-right-or-to-monitor-right;".into(),
            Win::Move(Dir::Up) => "move-window-up-or-to-workspace-up;".into(),
            Win::Move(Dir::Down) => "move-window-down-or-to-workspace-down;".into(),
            Win::Grow(Dir::Left) => "set-column-width \"-10%\";".into(),
            Win::Grow(Dir::Right) => "set-column-width \"+10%\";".into(),
            Win::Grow(Dir::Up) => "set-window-height \"-10%\";".into(),
            Win::Grow(Dir::Down) => "set-window-height \"+10%\";".into(),
            Win::Workspace(i) => format!("focus-workspace {i};"),
            Win::ToWorkspace(i) => format!("move-column-to-workspace {i};"),
            Win::StepWorkspace(i) if *i > 0 => "focus-workspace-down;".into(),
            Win::StepWorkspace(_) => "focus-workspace-up;".into(),
            Win::MoveStepWorkspace(i) if *i > 0 => "move-column-to-workspace-down;".into(),
            Win::MoveStepWorkspace(_) => "move-column-to-workspace-up;".into(),
            Win::Group => "toggle-column-tabbed-display;".into(),
            Win::PresetWidth => "switch-preset-column-width;".into(),
            Win::Center => "center-column;".into(),
            // Moving and resizing with Super and the mouse is built into niri; it has no pinned
            // windows, minimization, pseudotiling or scratchpad.
            Win::Drag | Win::Resize | Win::Snap(_) | Win::ToMonitor(_) | Win::Pin | Win::Minimize | Win::Pseudo | Win::Scratchpad | Win::ToScratchpad => return None,
        },
    })
}

/// What niri's own window switcher does for a shortcut of Digit's. It shows the windows live, so
/// it takes the place of Digit's while that would show pictures too; `None` for other shortcuts
/// and for keys niri wouldn't take there (it has to be held open by a modifier).
fn recent(b: &Bind) -> Option<&'static str> {
    let Act::Ctl(args) = &b.act else { return None };
    let does = match args.as_str() {
        "key windows" => "next-window;",
        "key windows-back" => "previous-window;",
        "key app-windows" => "next-window filter=\"app-id\";",
        _ => return None,
    };
    let keys = keybinds::normalize(&b.keys);
    let held = keys.split(['+', ' ']).any(|k| matches!(k, "SUPER" | "CTRL" | "ALT"));
    (held && !keys.contains("MOUSE")).then_some(does)
}

/// Whether the niri installed has a window switcher of its own (since 25.11).
fn switches(version: &str) -> bool {
    let number = version.split_whitespace().nth(1).unwrap_or_default();
    let mut parts = number.split('.').map(|p| p.parse::<u32>().unwrap_or(0));
    (parts.next().unwrap_or(0), parts.next().unwrap_or(0)) >= (25, 11)
}

fn own_switcher() -> bool {
    crate::prefs::flag(&crate::prefs::read(), "switcher_pictures", true)
        && std::process::Command::new("niri").arg("--version").output().is_ok_and(|o| switches(&String::from_utf8_lossy(&o.stdout)))
}

/// Whether niri can do what a shortcut does, for the Keyboard page.
pub fn supports(b: &Bind) -> bool {
    action(b).is_some()
}

/// digit-keybinds.kdl: every shortcut in effect that niri can do.
pub fn render_keybinds(binds: &[Bind]) -> String {
    render_with(binds, false)
}

/// `native`: niri's own window switcher takes the shortcuts that switch windows.
fn render_with(binds: &[Bind], native: bool) -> String {
    let mut switcher = String::new();
    // A shortcut on several combinations is bound once for each.
    let binds = &keybinds::expand(binds);
    let mut out = String::from(
        "// Generated by digit from its defaults and ~/.config/digit/keybinds.toml.\n\
         // Changes here are replaced: change shortcuts in digit Settings, or add your own in user.kdl.\n\n\
         binds {\n",
    );
    // niri refuses two binds on the same keys in one file. When a default lands on keys the
    // user gave to something else (or two defaults meet), the user's choice keeps them.
    let mut taken: Vec<String> = binds
        .iter()
        .filter(|b| keybinds::changed(&b.id) || b.id.starts_with("custom-"))
        .filter(|b| action(b).is_some())
        .map(|b| keybinds::normalize(&b.keys))
        .collect();
    let mut placed: Vec<String> = Vec::new();
    let mut group = "";
    for b in binds {
        // niri can't bind Super by itself yet; such a shortcut stays unbound there.
        if b.keys.trim().is_empty() || keybinds::super_alone(&b.keys) { continue; }
        let Some(act) = action(b) else { continue };
        let k = keybinds::normalize(&b.keys);
        let own = keybinds::changed(&b.id) || b.id.starts_with("custom-");
        if placed.contains(&k) || (!own && taken.contains(&k)) {
            continue;
        }
        placed.push(k.clone());
        if !own {
            taken.push(k);
        }
        if let Some(does) = recent(b).filter(|_| native) {
            switcher.push_str(&format!("        {} {{ {does} }}\n", keys(&b.keys)));
            continue;
        }
        if b.group != group {
            group = b.group;
            out.push_str(&format!("    // {group}\n"));
        }
        let mut props = Vec::new();
        let spawns = act.starts_with("spawn");
        if b.opts.locked {
            props.push("allow-when-locked=true".to_string());
        }
        if spawns && !b.opts.repeating {
            props.push("repeat=false".into());
        }
        if b.keys.split('+').any(|k| k.trim().to_ascii_lowercase().starts_with("mouse_")) {
            props.push("cooldown-ms=150".into());
        }
        // digit's own panels keep working even when an app inhibits shortcuts.
        if !b.window && !b.opts.locked {
            props.push("allow-inhibiting=false".into());
        }
        let props = if props.is_empty() { String::new() } else { format!(" {}", props.join(" ")) };
        out.push_str(&format!("    {}{props} hotkey-overlay-title={} {{ {act} }}\n", keys(&b.keys), kdl_str(&b.label)));
    }
    out.push_str("}\n");
    if native {
        // Keys named here take the place of all of niri's: its own for one app's windows stay
        // until the shortcut for that is set.
        if !binds.iter().any(|b| b.id == "app-windows" && !b.keys.trim().is_empty()) && !placed.iter().any(|k| *k == keybinds::normalize("ALT + GRAVE")) {
            switcher.push_str("        Alt+grave { next-window filter=\"app-id\"; }\n");
        }
        let (pad, round) = (16, rounding());
        out.push_str(&format!(
            "\nrecent-windows {{\n    highlight {{\n        active-color {}\n        padding {pad}\n        corner-radius {}\n    }}\n    binds {{\n{switcher}    }}\n}}\n",
            kdl_str(&accent()),
            round + pad,
        ));
    }
    out
}

/// Settings > Compositor in KDL: every value, with digit's defaults for the ones never changed.
/// niri can't switch a flag off from an included file, so an off flag is just left out.
fn compositor() -> String {
    crate::motion::refresh();
    crate::effects::invalidate();
    compositor_with(&crate::prefs::read(), crate::motion::reduced(), crate::effects::reduced())
}

fn compositor_with(t: &toml::Table, motion: bool, reduced: bool) -> String {
    let motion = motion || !crate::prefs::flag(t, "compositor_motion", true);
    let pick = |key: &str| t.get(&format!("hypr_{key}")).cloned();
    let text = |key: &str, def: &str| pick(key).and_then(|v| v.as_str().map(str::to_string)).or_else(|| Some(def.to_string()));
    let num = |key: &str, def: f64| pick(key).and_then(|v| v.as_float().or_else(|| v.as_integer().map(|i| i as f64))).or(Some(def));
    let flag = |key: &str, def: bool| pick(key).and_then(|v| v.as_bool()).or(Some(def));
    // niri's own settings, with no Hyprland counterpart.
    let niri_text = |key: &str, def: &str| t.get(&format!("niri_{key}")).and_then(|v| v.as_str().map(str::to_string)).or_else(|| Some(def.to_string()));
    let niri_flag = |key: &str, def: bool| t.get(&format!("niri_{key}")).and_then(|v| v.as_bool()).or(Some(def));
    let mut out = String::new();
    let (layouts, variants) = crate::xkb::joined(&crate::xkb::chosen(t));
    let mut xkb = vec![format!("layout {}", kdl_str(&layouts))];
    if !variants.is_empty() {
        xkb.push(format!("variant {}", kdl_str(&variants)));
    }
    let (switch, caps) = (crate::xkb::switch(t), text("caps", "normal"));
    if switch.is_some() || caps.is_some() {
        let mut opts = Vec::new();
        match caps.as_deref() {
            Some("escape") => opts.push("caps:escape"),
            Some("ctrl") => opts.push("ctrl:nocaps"),
            Some("swapescape") => opts.push("caps:swapescape"),
            _ => {}
        }
        opts.extend(switch);
        xkb.push(format!("options {}", kdl_str(&opts.join(","))));
    }
    let mut keyboard = Vec::new();
    if !xkb.is_empty() {
        keyboard.push(format!("xkb {{\n{}\n        }}", xkb.iter().map(|l| format!("            {l}")).collect::<Vec<_>>().join("\n")));
    }
    if let Some(v) = num("repeat_delay", 300.0) {
        keyboard.push(format!("repeat-delay {}", v.round() as i64));
    }
    if let Some(v) = num("repeat_rate", 30.0) {
        keyboard.push(format!("repeat-rate {}", v.round() as i64));
    }
    let speed = num("sensitivity", 0.0).map(|v| format!("accel-speed {:.2}", v.clamp(-1.0, 1.0)));
    let profile = text("accel", "adaptive").map(|v| format!("accel-profile {}", kdl_str(&v)));
    let mut touchpad: Vec<String> = Vec::new();
    if flag("tap", true) == Some(true) {
        touchpad.push("tap".into());
    }
    if niri_flag("dwt", true) == Some(true) {
        touchpad.push("dwt".into());
    }
    if let Some(sp) = niri_text("scroll", "normal") {
        touchpad.push(format!("scroll-factor {}", match sp.as_str() { "slow" => "0.5", "fast" => "1.5", _ => "1.0" }));
    }
    if flag("touch_natural", true) == Some(true) {
        touchpad.push("natural-scroll".into());
    }
    let mut mouse: Vec<String> = speed.iter().chain(profile.iter()).cloned().collect();
    if flag("mouse_natural", false) == Some(true) {
        mouse.push("natural-scroll".into());
    }
    touchpad.extend(speed.iter().chain(profile.iter()).cloned());
    let block = |name: &str, lines: &[String], indent: &str| {
        format!("{indent}{name} {{\n{}\n{indent}}}", lines.iter().map(|l| format!("{indent}    {l}")).collect::<Vec<_>>().join("\n"))
    };
    let mut input = Vec::new();
    if !keyboard.is_empty() {
        input.push(block("keyboard", &keyboard, "    "));
    }
    if !touchpad.is_empty() {
        input.push(block("touchpad", &touchpad, "    "));
    }
    if !mouse.is_empty() {
        input.push(block("mouse", &mouse, "    "));
    }
    if flag("follow_mouse", true) == Some(true) {
        input.push("    focus-follows-mouse".into());
    }
    if !input.is_empty() {
        out.push_str(&format!("input {{\n{}\n}}\n\n", input.join("\n")));
    }
    let mut layout = Vec::new();
    // niri has one gap, between windows and at the edges alike: twice Hyprland's inner gap.
    if let Some(v) = num("gaps_in", 4.0) {
        layout.push(format!("    gaps {}", (v * 2.0).round() as i64));
    }
    if let Some(w) = niri_text("column_width", "half") {
        let p = match w.as_str() {
            "third" => "0.33333",
            "two_thirds" => "0.66667",
            "full" => "1.0",
            _ => "0.5",
        };
        layout.push(format!("    default-column-width {{ proportion {p}; }}"));
    }
    if let Some(c) = niri_text("center", "never") {
        layout.push(format!("    center-focused-column {}", kdl_str(&c)));
    }
    if let Some(p) = niri_text("presets", "thirds") {
        let widths: &[&str] = if p == "halves" { &["0.5", "1.0"] } else { &["0.33333", "0.5", "0.66667"] };
        layout.push(format!("    preset-column-widths {{\n{}\n    }}", widths.iter().map(|w| format!("        proportion {w}")).collect::<Vec<_>>().join("\n")));
    }
    // The focused window is marked by a border or a ring around it, in digit's accent.
    let highlight = niri_text("highlight", "border");
    let width = num("border", 2.0);
    if highlight.is_some() || width.is_some() {
        let w = width.unwrap_or(2.0).round().max(1.0) as i64;
        let (active, inactive) = border_colors();
        // niri's border is off until a file turns it on, so say "on" explicitly.
        let on = |name: &str| format!("    {name} {{\n        on\n        width {w}\n        active-color {}\n        inactive-color {}\n    }}", kdl_str(&active), kdl_str(&inactive));
        let off = |name: &str| format!("    {name} {{\n        off\n    }}");
        match highlight.as_deref().unwrap_or("border") {
            _ if width.is_some_and(|v| v < 0.5) => {
                layout.push(off("border"));
                layout.push(off("focus-ring"));
            }
            "ring" => {
                layout.push(off("border"));
                layout.push(on("focus-ring"));
            }
            "none" => {
                layout.push(off("border"));
                layout.push(off("focus-ring"));
            }
            _ => {
                layout.push(on("border"));
                layout.push(off("focus-ring"));
            }
        }
    }
    // Reduced effects switch the compositor's shadows and blur off too.
    let flag = |key: &str, def: bool| if reduced && (key == "shadow" || key == "blur") { Some(false) } else { flag(key, def) };
    if let Some(on) = flag("shadow", true) {
        let softness = match text("shadow_size", "medium").as_deref() {
            Some("soft") => 16,
            Some("large") => 48,
            _ => 30,
        };
        layout.push(if on {
            format!("    shadow {{\n        on\n        softness {softness}\n        spread 4\n        offset x=0 y=6\n        color \"#00000066\"\n    }}")
        } else {
            "    shadow {\n        off\n    }".into()
        });
    }
    if !layout.is_empty() {
        out.push_str(&format!("layout {{\n{}\n}}\n\n", layout.join("\n")));
    }
    let mut cursor = crate::cursors::niri(t);
    if niri_flag("hide_cursor", false) == Some(true) {
        cursor.push("    hide-when-typing".into());
    }
    if !cursor.is_empty() {
        out.push_str(&format!("cursor {{\n{}\n}}\n\n", cursor.join("\n")));
    }
    out.push_str(&format!("overview {{\n    zoom {}\n}}\n\n", crate::overview::Size::read(t).zoom()));
    let moves = niri_text("motion", "normal").unwrap_or_default();
    // "slow" is from before there was one speed for everything.
    let pace = crate::motion::Speed::read(t).takes(300.0) / 300.0 * if moves == "slow" { 2.0 } else { 1.0 };
    if motion || moves == "off" {
        out.push_str("animations {\n    off\n}\n\n");
    } else if pace != 1.0 {
        out.push_str(&format!("animations {{\n    slowdown {:?}\n}}\n\n", (pace * 1000.0).round() / 1000.0));
    }
    if flag("blur", false) == Some(true) {
        let (passes, offset) = blurred(text("blur_strength", "medium").as_deref().unwrap_or("medium"));
        out.push_str(&format!("blur {{\n    passes {passes}\n    offset {offset}\n}}\n\nwindow-rule {{\n    background-effect {{\n        blur true\n    }}\n}}\n"));
    }
    out
}

/// digit's accent as a color: the one picked in Settings, else the wallpaper's.
pub(crate) fn accent() -> String {
    let picked = crate::prefs::text(&crate::prefs::read(), "ui_accent", "wallpaper");
    if picked.starts_with('#') && picked.len() == 7 {
        return picked;
    }
    crate::theme::load().map(|t| t.hex("primary")).filter(|h| h.starts_with('#')).unwrap_or_else(|| "#d0bcff".into())
}

/// niri's blur at a strength: how often, and how far apart it reads.
fn blurred(strength: &str) -> (i32, i32) {
    match strength {
        "light" => (2, 2),
        "strong" => (4, 5),
        _ => (3, 3),
    }
}

/// What the files above have niri draw around windows.
pub(crate) fn edges(t: &toml::Table, reduced: bool) -> crate::wm::edges::Edges {
    use crate::wm::edges::{Edges, Shadow, hex};
    let border = crate::prefs::number(t, "hypr_border", 2.0);
    let highlight = crate::prefs::text(t, "niri_highlight", "border");
    let (active, inactive) = border_colors();
    let softness = match crate::prefs::text(t, "hypr_shadow_size", "medium").as_str() {
        "soft" => 16.0,
        "large" => 48.0,
        _ => 30.0,
    };
    Edges {
        border: if border < 0.5 || highlight == "none" { 0.0 } else { border.round().max(1.0) },
        active: hex(&active),
        // A ring is only around the focused one.
        inactive: if highlight == "ring" { [0.0; 4] } else { hex(&inactive) },
        shadow: (crate::prefs::flag(t, "hypr_shadow", true) && !reduced).then_some(Shadow { color: [0.0, 0.0, 0.0, 0.4], offset: (0.0, 6.0), blur: softness, spread: 4.0 }),
        // niri's own saturation.
        blur: (crate::prefs::flag(t, "hypr_blur", false) && !reduced).then(|| {
            let (passes, offset) = blurred(&crate::prefs::text(t, "hypr_blur_strength", "medium"));
            crate::wm::blur::Blur::Niri { passes, offset: offset.into(), saturation: 1.5 }
        }),
    }
}

/// The focused window's border: digit's accent, or the plain grey of digit's default look.
fn border_colors() -> (String, String) {
    if crate::prefs::text(&crate::prefs::read(), "border_color", "accent") == "default" {
        ("#595959".into(), "#5959591a".into())
    } else {
        (accent(), "#ffffff14".into())
    }
}

fn decorations() -> String {
    fill(DECORATIONS, &[("rounding", &rounding().to_string())])
}

// niri uses the FIRST matching output block, rather than merging duplicate blocks.
// Keep startup focus in the same Settings-owned block as the output's mode and position.
fn primary(prefs: &toml::Table, outputs: &str) -> String {
    let name = crate::prefs::text(prefs, "primary_monitor", "");
    let header = format!("output {} {{", kdl_str(&name));
    let mut text = String::new();
    let mut found = false;
    for line in outputs.lines() {
        if line.trim() == "focus-at-startup" { continue; }
        text.push_str(line);
        text.push('\n');
        if !name.is_empty() && line.trim() == header {
            text.push_str("    focus-at-startup\n");
            found = true;
        }
    }
    if !name.is_empty() && !found {
        text.push_str(&format!("output {} {{\n    focus-at-startup\n}}\n", kdl_str(&name)));
    }
    text
}

/// Rewrites digit's niri folder from digit's settings. niri notices the change by itself.
pub fn sync() -> Result<bool, String> {
    if !installed() {
        return Ok(false);
    }
    crate::setup::generate(&niri(), false, generate)
}

fn base_with(prefs: &toml::Table, gpu: &str) -> String {
    let qt = if crate::prefs::flag(prefs, "theme_qt", false) { "    QT_QPA_PLATFORMTHEME \"qt6ct\"\n" } else { "" };
    fill(BASE, &[("gpu", gpu), ("qt", qt)])
}

fn generate(root: &std::path::Path) -> Result<bool, String> {
    let d = root.join("digit");
    let mut changed = crate::setup::entry(root, "config.kdl", MAIN, "user.kdl", "//")?;
    let e = |e: std::io::Error| format!("Could not write {}: {e}", d.display());
    let binds = keybinds::effective();
    changed |= write_if_changed(&d.join("init.kdl"), INIT).map_err(e)?;
    let enabled = crate::hyprconf::nvidia_env();
    let gpu = crate::hyprconf::NVIDIA_ENV.iter().filter(|_| enabled).map(|(k, v)| format!("    {k} \"{v}\"\n")).collect::<String>();
    changed |= write_if_changed(&d.join("digit-base.kdl"), &base_with(&crate::prefs::read(), &gpu)).map_err(e)?;
    // niri wants one layout or input block per file, so the settings get their own.
    let settings = format!("// Settings > Compositor. Written by digit; change them in digit Settings.\n// niri can't switch a setting like tap-to-click off from here; turn those off in user.kdl.\n\n{}", compositor());
    changed |= write_if_changed(&d.join("digit-compositor.kdl"), &settings).map_err(e)?;
    changed |= write_if_changed(&d.join("digit-decorations.kdl"), &decorations()).map_err(e)?;
    let outputs_path = root.join("digit-outputs.kdl");
    let outputs = match std::fs::read_to_string(&outputs_path) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(error) => return Err(e(error)),
    };
    changed |= write_if_changed(&outputs_path, &primary(&crate::prefs::read(), &outputs)).map_err(e)?;
    let rules = format!("{RULES}{}", crate::winrules::kdl(&crate::winrules::read(&crate::prefs::read())));
    changed |= write_if_changed(&d.join("digit-rules.kdl"), &rules).map_err(e)?;
    changed |= write_if_changed(&d.join("digit-keybinds.kdl"), &render_with(&binds, own_switcher())).map_err(e)?;
    changed |= write_if_changed(&d.join("digit-autostart.kdl"), &fill(AUTOSTART, &[("digit", &kdl_str(&bin().join("digitctl").display().to_string()))])).map_err(e)?;
    Ok(changed)
}

/// Prepares the session without a display.
pub fn prepare() -> Result<(), String> {
    crate::setup::generate(&niri(), true, generate).map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kdl_strings_spell_out_control_characters() {
        assert_eq!(kdl_str("a\rb\tc\u{7}d\"e\\f\ng"), "\"a\\u{d}b\\u{9}c\\u{7}d\\\"e\\\\f\\ng\"");
        assert!(!kdl_str("x\u{0}\u{1b}\u{85}y").chars().any(char::is_control));
    }

    #[test]
    fn niris_own_switcher_takes_the_window_shortcuts_where_it_can() {
        let bind = |id: &str, keys: &str| Bind { keys: keys.into(), ..keybinds::defaults().into_iter().find(|b| b.id == id).unwrap() };
        let binds = [bind("launcher", "ALT + SPACE"), bind("windows", "ALT + TAB"), bind("windows-back", "ALT + SHIFT + TAB"), bind("app-windows", "")];
        let own = render_with(&binds, true);
        let (usual, switcher) = own.split_once("recent-windows").unwrap();
        assert!(usual.contains("launcher") && !usual.contains("Tab"), "{own}");
        assert!(switcher.contains("Alt+Tab { next-window; }") && switcher.contains("Alt+Shift+Tab { previous-window; }"), "{own}");
        assert!(switcher.contains("Alt+grave { next-window filter=\"app-id\"; }"), "{own}");
        // Set to a key of its own, or one with no modifier, which only Digit's can take.
        let own = render_with(&[bind("app-windows", "SUPER + U")], true);
        assert!(own.contains("Super+U { next-window filter=\"app-id\"; }") && !own.contains("grave"), "{own}");
        assert!(recent(&bind("windows", "F1")).is_none() && recent(&bind("windows", "SHIFT + F1")).is_none());
        assert!(!render_with(&binds, false).contains("recent-windows"));
        assert!(switches("niri 25.11 (abc)") && switches("niri 26.04.1") && !switches("niri 25.08 (v25.08)") && !switches(""));
    }

    #[test]
    fn qt_environment_is_opt_in() {
        assert!(!base_with(&toml::Table::new(), "").contains("QT_QPA_PLATFORMTHEME"));
        assert!(base_with(&"theme_qt = true".parse().unwrap(), "").contains("QT_QPA_PLATFORMTHEME \"qt6ct\""));
    }

    #[test]
    fn layouts_keep_their_variants_and_one_alone_has_no_switch_keys() {
        let two = compositor_with(&"hypr_kb_layout = 'us, tr'\nhypr_kb_variant = ',f'\nhypr_layout_switch = 'caps'".parse().unwrap(), false, false);
        assert!(two.contains("layout \"us,tr\"") && two.contains("variant \",f\"") && two.contains("grp:caps_toggle"), "{two}");
        let one = compositor_with(&"hypr_layout_switch = 'caps'".parse().unwrap(), false, false);
        assert!(!one.contains("grp:") && !one.contains("variant"), "{one}");
    }

    #[test]
    fn niri_moves_at_the_speed_of_everything_else() {
        let of = |s: &str| compositor_with(&s.parse().unwrap(), false, false);
        assert!(!of("").contains("animations {"));
        assert!(of("animation_speed = 'relaxed'").contains("slowdown 1.219\n") && of("animation_speed = 'fast'").contains("slowdown 0.7\n"));
        assert!(of("animation_speed = 'fast'\nniri_motion = 'off'").contains("animations {\n    off\n}"));
    }

    #[test]
    fn compositor_animations_off_stills_niri() {
        let t: toml::Table = "compositor_motion = false\nniri_motion = 'slow'".parse().unwrap();
        assert!(compositor_with(&t, false, false).contains("animations {\n    off\n}"));
    }

    #[test]
    fn reduced_motion_disables_niri_animations_without_changing_stored_choices() {
        for choice in ["normal", "slow", "off"] {
            let t: toml::Table = format!("reduce_motion = true\nniri_motion = '{choice}'").parse().unwrap();
            let stored = toml::to_string(&t).unwrap();
            let rendered = compositor_with(&t, crate::effects::effective(&t, "reduce_motion", false), false);
            assert!(rendered.contains("animations {\n    off\n}"));
            assert!(!rendered.contains("slowdown"));
            let restored = compositor_with(&t, false, false);
            match choice {
                "normal" => assert!(!restored.contains("animations {")),
                "slow" => assert!(restored.contains("animations {\n    slowdown 2.0\n}")),
                _ => assert!(restored.contains("animations {\n    off\n}")),
            }
            assert_eq!(toml::to_string(&t).unwrap(), stored, "config.toml choices stay stored");
        }
    }

    #[test]
    fn effects_never_change_niri_motion() {
        let t = "niri_motion = 'slow'\nhypr_blur = true\nhypr_shadow = true".parse().unwrap();
        for motion in [false, true] {
            let normal = compositor_with(&t, motion, false);
            let reduced = compositor_with(&t, motion, true);
            let animations = if motion { "animations {\n    off\n}" } else { "animations {\n    slowdown 2.0\n}" };
            assert!(normal.contains(animations));
            assert!(reduced.contains(animations));
            assert!(normal.contains("shadow {\n        on"));
            assert!(reduced.contains("shadow {\n        off"));
            assert!(normal.contains("blur true"));
            assert!(!reduced.contains("blur true"));
        }
    }

    #[test]
    fn primary_focus_preserves_geometry_and_never_duplicates_output_blocks() {
        let prefs = "primary_monitor = 'DP-1'".parse().unwrap();
        let outputs = "output \"DP-1\" {\n    mode \"2560x1440@144\"\n    scale 1.25\n    position x=1920 y=0\n}\noutput \"eDP-1\" {\n    focus-at-startup\n    off\n}\n";
        let rendered = primary(&prefs, outputs);
        assert_eq!(rendered.matches("output \"DP-1\"").count(), 1);
        assert_eq!(rendered.matches("focus-at-startup").count(), 1);
        assert!(rendered.starts_with("output \"DP-1\" {\n    focus-at-startup\n    mode"));
        assert!(rendered.contains("scale 1.25\n    position x=1920 y=0"));
        assert!(rendered.contains("output \"eDP-1\" {\n    off\n}"));
        assert_eq!(primary(&prefs, &rendered), rendered);
        assert!(!primary(&toml::Table::new(), &rendered).contains("focus-at-startup"));
    }

    #[test]
    fn primary_focus_can_precede_the_first_display_layout_and_keeps_unplugged_outputs() {
        let prefs = "primary_monitor = 'HDMI-A-1'".parse().unwrap();
        let rendered = primary(&prefs, "output \"DP-1\" {\n    off\n}\n");
        assert!(rendered.contains("output \"HDMI-A-1\" {\n    focus-at-startup\n}"));
        assert!(rendered.contains("output \"DP-1\" {\n    off\n}"));
        assert_eq!(primary(&prefs, &rendered), rendered);
    }

    #[test]
    fn primary_output_names_are_kdl_strings() {
        let mut prefs = toml::Table::new();
        prefs.insert("primary_monitor".into(), toml::Value::String("DP-\"1".into()));
        assert!(primary(&prefs, "").contains("output \"DP-\\\"1\" {"));
    }

    #[test]
    fn wheel_names_convert_to_niri_scroll_triggers() {
        assert_eq!(keys("SUPER + mouse_up"), "Super+WheelScrollUp");
        assert_eq!(keys("SUPER + SHIFT + mouse_down"), "Super+Shift+WheelScrollDown");
    }

    #[test]
    fn wheel_focus_actions_use_native_niri_focus_and_cooldown() {
        let binds: Vec<_> = keybinds::defaults().into_iter().filter(|b| matches!(b.id.as_str(), "focus-up" | "workspace-next" | "workspace-prev") || b.id.starts_with("window-")).collect();
        let rendered = render_keybinds(&binds);
        assert!(rendered.contains("Super+Up hotkey-overlay-title=\"Focus up or the previous workspace\" { focus-window-or-workspace-up; }"));
        assert!(rendered.contains("Super+WheelScrollUp cooldown-ms=150 hotkey-overlay-title=\"Previous workspace\" { focus-workspace-up; }"));
        assert!(rendered.contains("Super+WheelScrollDown cooldown-ms=150 hotkey-overlay-title=\"Next workspace\" { focus-workspace-down; }"));
        assert!(rendered.contains("Super+Shift+WheelScrollDown cooldown-ms=150 hotkey-overlay-title=\"Next window\" { focus-window-down-or-column-right; }"));
        assert!(rendered.contains("Super+Shift+WheelScrollUp cooldown-ms=150 hotkey-overlay-title=\"Previous window\" { focus-window-up-or-column-left; }"));
    }

    #[test]
    fn focus_left_and_right_include_monitor_fallbacks() {
        let binds: Vec<_> = keybinds::defaults().into_iter().filter(|b| b.id == "focus-left" || b.id == "focus-right").collect();
        let rendered = render_keybinds(&binds);
        assert!(rendered.contains("focus-column-or-monitor-left;"));
        assert!(rendered.contains("focus-column-or-monitor-right;"));
    }

}
