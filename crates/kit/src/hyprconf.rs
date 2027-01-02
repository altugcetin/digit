//! Digit-owned Hyprland session config in ~/.config/digit/hyprland.

use crate::keybinds::{self, Act, Bind, Win};
use std::path::{Path, PathBuf};

pub fn hypr() -> PathBuf {
    gtk::glib::user_config_dir().join("digit/hyprland")
}

pub fn dir() -> PathBuf {
    hypr().join("digit")
}

/// Whether this is the Hyprland with Digit session.
pub fn installed() -> bool {
    crate::setup::session::owns(crate::setup::Kind::Hyprland)
}

/// Where digit's programs live, so the config can start them by full path.
pub(crate) fn bin() -> PathBuf {
    std::env::current_exe().ok().and_then(|p| p.parent().map(Path::to_path_buf)).unwrap_or_else(|| gtk::glib::home_dir().join(".local/bin"))
}

pub fn lua_str(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            c if c.is_ascii_control() => out.push_str(&format!("\\{:03}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

pub(crate) fn terminal() -> String {
    crate::terminal::command()
}

/// Which way a direction steps through workspaces: back up or left, on down or right.
fn step(d: keybinds::Dir) -> i8 {
    if matches!(d, keybinds::Dir::Up | keybinds::Dir::Left) { -1 } else { 1 }
}

/// Left and right mean columns in the scrolling layout: the same keys focus or swap whole
/// columns there, and act on windows everywhere else. Up and down stay as they are.
fn scrolling(d: keybinds::Dir, tiled: String, column: &str) -> String {
    let Some(side) = side(d) else { return tiled };
    format!("per_layout({{ default = {tiled}, scrolling = hl.dsp.layout(\"{column} {side}\") }})")
}

/// The scrolling layout's name for a side: left and right are columns there.
fn side(d: keybinds::Dir) -> Option<&'static str> {
    match d {
        keybinds::Dir::Left => Some("l"),
        keybinds::Dir::Right => Some("r"),
        _ => None,
    }
}

/// Whether Hyprland can do what this shortcut does.
pub fn supports(b: &Bind) -> bool {
    !matches!(b.act, Act::Window(Win::Snap(_) | Win::PresetWidth | Win::Center))
}

/// `b`'s action as Lua. `across`: workspaces lie side by side, so left and right reach them at
/// the edge instead of up and down (see [`keybinds::spaces_across`]).
fn action(b: &Bind, across: bool) -> Option<String> {
    let bin = bin();
    let exec = |cmd: String| format!("hl.dsp.exec_cmd({})", lua_str(&cmd));
    Some(match &b.act {
        Act::Ctl(args) => exec(format!("{} {args}", bin.join("digitctl").display())),
        Act::Run(cmd) => exec(format!("{}", bin.join(cmd).display())),
        Act::Shell(cmd) => exec(cmd.clone()),
        Act::Terminal => exec(terminal()),
        Act::Window(w) => match w {
            Win::Close => "hl.dsp.window.close()".into(),
            Win::Minimize => "hl.dsp.window.move({ workspace = \"special:minimized\", follow = false })".into(),
            Win::Float => "hl.dsp.window.float({ action = \"toggle\" })".into(),
            Win::Pseudo => "hl.dsp.window.pseudo()".into(),
            Win::Maximize => "per_layout({ default = hl.dsp.window.fullscreen({ mode = 1 }), scrolling = column_maximize })".into(),
            Win::Fullscreen => "hl.dsp.window.fullscreen({ mode = 0 })".into(),
            // Toward the workspaces, nothing to focus or move past means the workspace that way.
            // The window that way is found by digit, on the same workspace only: Hyprland's own
            // search goes on to a monitor that way, or to a window beside, before a workspace.
            Win::Focus(d) => {
                let cross = keybinds::crosses(*d, across);
                let tiled = if cross { format!("focus_toward(\"{}\", {})", d.name(), step(*d)) } else { format!("focus_toward(\"{}\")", d.name()) };
                match side(*d) {
                    Some(s) => {
                        let column = format!("hl.dsp.layout(\"focus {s}\")");
                        let column = if cross { format!("focus_or_workspace({column}, {})", step(*d)) } else { column };
                        format!("per_layout({{ default = {tiled}, scrolling = {column} }})")
                    }
                    None => tiled,
                }
            }
            Win::Move(d) if keybinds::crosses(*d, across) => {
                let tiled = format!("move_toward(\"{}\", {})", d.name(), step(*d));
                match side(*d) {
                    Some(s) => format!("per_layout({{ default = {tiled}, scrolling = move_or_workspace(hl.dsp.layout(\"swapcol {s}\"), {}) }})", step(*d)),
                    None => tiled,
                }
            }
            Win::Move(d) => scrolling(*d, format!("hl.dsp.window.move({{ direction = \"{}\" }})", d.name()), "swapcol"),
            Win::Workspace(i) => format!("hl.dsp.focus({{ workspace = {i} }})"),
            Win::ToWorkspace(i) => format!("hl.dsp.window.move({{ workspace = {i} }})"),
            // cycle_next doesn't scroll the view, so the scrolling layout steps through columns.
            Win::StepWindow(i) => {
                let d = if *i > 0 { keybinds::Dir::Right } else { keybinds::Dir::Left };
                scrolling(d, format!("hl.dsp.window.cycle_next({{ next = {} }})", *i > 0), "focus")
            }
            Win::StepWorkspace(i) => format!("step_workspace({i})"),
            Win::MoveStepWorkspace(i) => format!("move_step_workspace({i})"),
            Win::Drag => "hl.dsp.window.drag()".into(),
            Win::ToMonitor(step) => format!("hl.dsp.window.move({{ monitor = \"{step:+}\" }})"),
            Win::Resize => "hl.dsp.window.resize()".into(),
            Win::Grow(d) => {
                let (x, y) = match d {
                    keybinds::Dir::Left => (-40, 0),
                    keybinds::Dir::Right => (40, 0),
                    keybinds::Dir::Up => (0, -40),
                    keybinds::Dir::Down => (0, 40),
                };
                let resize = |k: i32| format!("hl.dsp.window.resize({{ x = {}, y = {}, relative = true }})", x * k, y * k);
                // Dwindle turns pixels into a split ratio, so it needs longer steps to be felt.
                let (tiled, dwindle) = (resize(1), resize(3));
                match d {
                    // Scrolling columns grow and shrink by a share of the screen instead.
                    keybinds::Dir::Left => format!("per_layout({{ default = {tiled}, dwindle = {dwindle}, scrolling = hl.dsp.layout(\"colresize -0.1\") }})"),
                    keybinds::Dir::Right => format!("per_layout({{ default = {tiled}, dwindle = {dwindle}, scrolling = hl.dsp.layout(\"colresize +0.1\") }})"),
                    _ => format!("per_layout({{ default = {tiled}, dwindle = {dwindle} }})"),
                }
            }
            Win::Pin => "hl.dsp.window.pin()".into(),
            Win::Group => "hl.dsp.group.toggle()".into(),
            Win::Scratchpad => "hl.dsp.workspace.toggle_special(\"scratchpad\")".into(),
            Win::ToScratchpad => "hl.dsp.window.move({ workspace = \"special:scratchpad\" })".into(),
            // Unsupported actions stay out of Hyprland's file.
            Win::Snap(_) | Win::PresetWidth | Win::Center => return None,
        },
    })
}

/// digit-keybinds.lua: every shortcut in effect, each unbinding its keys first so digit's
/// binding replaces whatever the user's config put there.
pub fn render_keybinds(binds: &[Bind]) -> String {
    render_keybinds_with(binds, keybinds::spaces_across())
}

fn render_keybinds_with(binds: &[Bind], across: bool) -> String {
    // A shortcut on several combinations is bound once for each.
    let binds = &keybinds::expand(binds);
    let mut out = String::from(
        "-- Generated by digit from its defaults and ~/.config/digit/keybinds.toml.\n\
         -- Changes here are replaced: change shortcuts in digit Settings, or add your own in user.lua.\n\n\
         local function bind(keys, action, opts)\n    hl.unbind(keys)\n    hl.bind(keys, action, opts)\nend\n\n\
         -- Picks the action for the layout of the workspace in front when the keys are pressed,\n\
         -- so one shortcut can mean different things in dwindle and scrolling.\n\
         local function per_layout(actions)\n    return function()\n        local ws = hl.get_active_special_workspace() or hl.get_active_workspace()\n        local w = hl.get_active_window()\n        -- A floating window isn't part of the layout underneath it.\n        local action = ws and not (w and w.floating) and actions[ws.tiled_layout] or actions.default\n        if type(action) == \"function\" then\n            action()\n        elseif action then\n            hl.dispatch(action)\n        end\n    end\nend\n\n\
         -- In scrolling, maximize widens the column to the whole screen and back to the width it had.\n\
         local widths = {}\n\
         local function column_maximize()\n    local w = hl.get_active_window()\n    local m = hl.get_active_monitor()\n    if not w or not m then\n        return\n    end\n    local share = w.size.x / (m.width / m.scale)\n    if share < 0.9 then\n        -- Remember the width to the nearest 5%, as the window itself is a little narrower than its column.\n        widths[w.address] = string.format(\"%.2f\", math.floor(share * 20 + 0.5) / 20)\n        hl.dispatch(hl.dsp.layout(\"colresize 1.0\"))\n    else\n        local back = widths[w.address] or tostring(hl.get_config(\"scrolling.column_width\") or 0.5)\n        widths[w.address] = nil\n        hl.dispatch(hl.dsp.layout(\"colresize \" .. back))\n    end\nend\n\n\
         -- Runs a dispatcher, or a function such as per_layout's.\n\
         local function run(action)\n    if type(action) == \"function\" then\n        action()\n    else\n        hl.dispatch(action)\n    end\nend\n\n\
         -- The special workspace shown on this monitor, such as the scratchpad, by the name\n\
         -- toggle_special takes.\n\
         local function shown_special()\n    local s = hl.get_active_special_workspace()\n    return s and s.name and (s.name:gsub(\"^special:\", \"\"))\nend\n\n\
         -- The workspace `step` away on this monitor among those in use. Past the last one, a new\n\
         -- empty one, as the workspace pill offers, and then `true` as well; nothing before the\n\
         -- first. Special workspaces have no number and are never stepped to.\n\
         local function workspace_after(step)\n    local here = hl.get_active_workspace()\n    if not here or not here.id then\n        return nil\n    end\n    local monitor = here.monitor and here.monitor.name\n    local found, empty\n    for _, ws in ipairs(hl.get_workspaces()) do\n        if ws.id and not ws.special and ws.id > 0 and ws.monitor and ws.monitor.name == monitor then\n            if ws.windows == 0 then\n                if ws.id > here.id and (not empty or ws.id < empty) then\n                    empty = ws.id\n                end\n            elseif step > 0 and ws.id > here.id and (not found or ws.id < found) then\n                found = ws.id\n            elseif step < 0 and ws.id < here.id and (not found or ws.id > found) then\n                found = ws.id\n            end\n        end\n    end\n    if found or step < 0 or here.windows == 0 then\n        return found\n    end\n    if empty then\n        return empty, true\n    end\n    local taken = {}\n    for _, ws in ipairs(hl.get_workspaces()) do\n        if ws.id then\n            taken[ws.id] = true\n        end\n    end\n    local id = here.id + 1\n    while taken[id] do\n        id = id + 1\n    end\n    return id, true\nend\n\n\
         -- Over a special workspace these step from the workspace under it, and close it as they go.\n\
         local function step_workspace(step)\n    return function()\n        local id = workspace_after(step)\n        if not id then\n            return\n        end\n        local special = shown_special()\n        if special then\n            hl.dispatch(hl.dsp.workspace.toggle_special(special))\n        end\n        hl.dispatch(hl.dsp.focus({ workspace = id }))\n    end\nend\n\n\
         local function move_step_workspace(step)\n    return function()\n        local id = workspace_after(step)\n        if not id or not hl.get_active_window() then\n            return\n        end\n        local special = shown_special()\n        if special then\n            -- Out of the special workspace, which then closes, and along with the window.\n            hl.dispatch(hl.dsp.window.move({ workspace = id, follow = false }))\n            hl.dispatch(hl.dsp.workspace.toggle_special(special))\n            hl.dispatch(hl.dsp.focus({ workspace = id }))\n        else\n            hl.dispatch(hl.dsp.window.move({ workspace = id }))\n        end\n    end\nend\n\n\
         -- Focuses the window that way; with none there, the workspace that way.\n\
         local function focus_or_workspace(focus, step)\n    return function()\n        local before = hl.get_active_window()\n        run(focus)\n        local after = hl.get_active_window()\n        if (before and before.address) == (after and after.address) then\n            step_workspace(step)()\n        end\n    end\nend\n\n\
         -- Moves the window that way; at the edge, where it can't go further, to the workspace that way.\n\
         local function move_or_workspace(move, step)\n    return function()\n        local w = hl.get_active_window()\n        if not w then\n            return\n        end\n        local before = string.format(\"%s %s %s\", w.workspace and w.workspace.id or 0, w.at.x, w.at.y)\n        run(move)\n        local now = hl.get_active_window()\n        local after = now and string.format(\"%s %s %s\", now.workspace and now.workspace.id or 0, now.at.x, now.at.y)\n        if now and now.address == w.address and after == before then\n            move_step_workspace(step)()\n        end\n    end\nend\n\n\
         -- The box a monitor covers in the layout, in the units windows use.\n\
         local function monitor_box(m)\n    local w, h = m.width / m.scale, m.height / m.scale\n    if m.transform % 2 == 1 then\n        w, h = h, w\n    end\n    return { m.x, m.y, w, h }\nend\n\n\
         -- Of the boxes in `list` (x, y, width, height and the thing it is), the one that lies `dir`\n\
         -- of box `a`: past its edge that way, sharing the most of its side first and nearest next.\n\
         local function nearest(dir, a, list)\n    local best, rank, dist\n    for _, b in ipairs(list) do\n        local across, ahead\n        if dir == \"left\" or dir == \"right\" then\n            across = math.min(a[2] + a[4], b[2] + b[4]) - math.max(a[2], b[2])\n            ahead = dir == \"right\" and b[1] + b[3] / 2 - (a[1] + a[3]) or a[1] - (b[1] + b[3] / 2)\n        else\n            across = math.min(a[1] + a[3], b[1] + b[3]) - math.max(a[1], b[1])\n            ahead = dir == \"down\" and b[2] + b[4] / 2 - (a[2] + a[4]) or a[2] - (b[2] + b[4] / 2)\n        end\n        if ahead > 0 then\n            local r = across > 0 and 0 or 1\n            local d = ahead + math.max(0, -across)\n            if not best or r < rank or (r == rank and d < dist) then\n                best, rank, dist = b.item, r, d\n            end\n        end\n    end\n    return best\nend\n\n\
         -- The window `dir` of the focused one on its own workspace; never one on another monitor,\n\
         -- and never one beside it when there is none that way.\n\
         local function window_toward(dir)\n    local w = hl.get_active_window()\n    if not w or not w.workspace then\n        return nil\n    end\n    local list = {}\n    for _, o in ipairs(hl.get_windows()) do\n        if o.address ~= w.address and o.mapped and not o.hidden and o.workspace and o.workspace.name == w.workspace.name then\n            list[#list + 1] = { o.at.x, o.at.y, o.size.x, o.size.y, item = o }\n        end\n    end\n    return nearest(dir, { w.at.x, w.at.y, w.size.x, w.size.y }, list)\nend\n\n\
         -- The monitor `dir` of the focused one.\n\
         local function monitor_toward(dir)\n    local here = hl.get_active_monitor()\n    if not here then\n        return nil\n    end\n    local list = {}\n    for _, m in ipairs(hl.get_monitors()) do\n        if m.name ~= here.name and m.enabled ~= false and not m.is_mirror then\n            local box = monitor_box(m)\n            box.item = m\n            list[#list + 1] = box\n        end\n    end\n    return nearest(dir, monitor_box(here), list)\nend\n\n\
         -- Focuses the window `dir` on this workspace. With none there and a `step`, a workspace in use\n\
         -- that way, then the monitor that way, then a new workspace; without one, the monitor that way.\n\
         local function focus_toward(dir, step)\n    return function()\n        local o = window_toward(dir)\n        if o then\n            hl.dispatch(hl.dsp.focus({ window = \"address:\" .. o.address }))\n            return\n        end\n        local id, fresh\n        if step then\n            id, fresh = workspace_after(step)\n            if id and not fresh then\n                step_workspace(step)()\n                return\n            end\n        end\n        local m = monitor_toward(dir)\n        if m then\n            hl.dispatch(hl.dsp.focus({ monitor = m.name }))\n        elseif id then\n            step_workspace(step)()\n        end\n    end\nend\n\n\
         -- Moves the window `dir`, past the one there; with none there, to a workspace in use that way,\n\
         -- then to the monitor that way, then to a new workspace. A floating window moves as Hyprland\n\
         -- moves it, on to the workspace at the edge.\n\
         local function move_toward(dir, step)\n    return function()\n        local w = hl.get_active_window()\n        if not w then\n            return\n        end\n        if w.floating then\n            move_or_workspace(hl.dsp.window.move({ direction = dir }), step)()\n            return\n        end\n        if window_toward(dir) then\n            hl.dispatch(hl.dsp.window.move({ direction = dir }))\n            return\n        end\n        local id, fresh = workspace_after(step)\n        if id and not fresh then\n            move_step_workspace(step)()\n            return\n        end\n        local m = monitor_toward(dir)\n        if m then\n            hl.dispatch(hl.dsp.window.move({ monitor = m.name }))\n        elseif id then\n            move_step_workspace(step)()\n        end\n    end\nend\n\n\
         -- Settings lets keys through to itself while you record a new shortcut; Escape leaves.\n\
         hl.define_submap(\"digit-capture\", function()\n    hl.bind(\"ESCAPE\", hl.dsp.submap(\"reset\"))\nend)\n\n",
    );
    out.push_str(&format!(
        "-- While digit's overview is open these are for the window under the pointer there. The focused\n\
         -- one is somewhere behind it, and Hyprland leaves it focused until the overview closes.\n\
         local function aimed(id, action)\n    return function()\n        for _, l in ipairs(hl.get_layers({{ namespace = \"digit-overview\" }})) do\n            -- Closing, it has let go of the keyboard.\n            if l.mapped and l.keyboard_interactivity == 1 then\n                hl.dispatch(hl.dsp.exec_cmd({} .. id))\n                return\n            end\n        end\n        run(action)\n    end\nend\n\n",
        lua_str(&format!("{} key window ", bin().join("digitctl").display()))
    ));
    // A saved override keeps its keys if a new default lands on the same combination.
    let taken: Vec<_> = binds.iter().filter(|b| supports(b) && (keybinds::changed(&b.id) || b.id.starts_with("custom-"))).map(|b| keybinds::normalize(&b.keys)).collect();
    let mut placed = Vec::new();
    let mut group = "";
    for b in binds.iter().filter(|b| supports(b) && !b.keys.trim().is_empty()) {
        let k = keybinds::normalize(&b.keys);
        let own = keybinds::changed(&b.id) || b.id.starts_with("custom-");
        if placed.contains(&k) || (!own && taken.contains(&k)) {
            continue;
        }
        placed.push(k);
        if b.group != group {
            group = b.group;
            out.push_str(&format!("-- {group}\n"));
        }
        let mut opts = Vec::new();
        if b.opts.locked {
            opts.push("locked = true");
        }
        if b.opts.repeating {
            opts.push("repeating = true");
        }
        if b.opts.mouse {
            opts.push("mouse = true");
        }
        // Super by itself: either Super key let go, which Hyprland skips when it was held for
        // something else.
        if keybinds::super_alone(&b.keys) {
            opts.push("release = true");
        }
        let opts = if opts.is_empty() { String::new() } else { format!(", {{ {} }}", opts.join(", ")) };
        let act = match (&b.act, action(b, across).unwrap()) {
            (Act::Window(w), act) if w.aims() => format!("aimed({}, {act})", lua_str(&b.id)),
            (_, act) => act,
        };
        let keys: &[&str] = if keybinds::super_alone(&b.keys) { &["Super_L", "Super_R"] } else { &[b.keys.as_str()] };
        for keys in keys {
            out.push_str(&format!("bind({}, {act}{opts}) -- {}\n", lua_str(keys), b.label.replace(['\r', '\n'], " ")));
        }
    }
    out
}

/// The default files, kept as plain Lua in data/hypr. `{{name}}` marks a value filled in when
/// the file is written.
const INIT: &str = include_str!("../../../data/hypr/init.lua");
const AUTOSTART: &str = include_str!("../../../data/hypr/digit-autostart.lua");
const RULES: &str = include_str!("../../../data/hypr/digit-rules.lua");
const BASE: &str = include_str!("../../../data/hypr/digit-base.lua");
const DECORATIONS: &str = include_str!("../../../data/hypr/digit-decorations.lua");
const WORKSPACES: &str = include_str!("../../../data/hypr/digit-workspaces.lua");
const MONITORS: &str = include_str!("../../../data/hypr/digit-monitors.lua");
const MAIN: &str = include_str!("../../../data/hypr/hyprland.lua");

/// Hyprland's native tiling layouts.
pub const LAYOUTS: [(&str, &str); 3] = [("dwindle", "Dwindle"), ("master", "Master"), ("scrolling", "Scrolling")];

pub fn layout(value: &str) -> &str {
    LAYOUTS.iter().find(|(key, _)| *key == value).map_or("dwindle", |(key, _)| *key)
}

pub fn tiled_layout(prefs: &toml::Table) -> &str {
    layout(prefs.get("hypr_tiling").and_then(toml::Value::as_str).unwrap_or("dwindle"))
}

pub(crate) fn fill(template: &str, values: &[(&str, &str)]) -> String {
    let mut out = template.to_string();
    for (k, v) in values {
        out = out.replace(&format!("{{{{{k}}}}}"), v);
    }
    out
}

fn autostart() -> String {
    let path = bin().join("digitctl").display().to_string().replace('\'', "'\\''");
    fill(AUTOSTART, &[("digit", &lua_str(&format!("'{path}' supervise")))])
}

/// Connector-keyed assignments include unplugged displays. Ignore invalid numbers and
/// resolve duplicate assignments deterministically, so each workspace has one home.
pub fn workspace_monitors(prefs: &toml::Table) -> std::collections::BTreeMap<String, Vec<u8>> {
    let mut monitors = std::collections::BTreeMap::new();
    let mut used = std::collections::BTreeSet::new();
    if let Some(table) = prefs.get("monitor_workspaces").and_then(toml::Value::as_table) {
        for (name, value) in table {
            let mut numbers: Vec<u8> = value.as_array().into_iter().flatten().filter_map(toml::Value::as_integer).filter(|n| (1..=10).contains(n)).map(|n| n as u8).collect();
            numbers.sort_unstable();
            numbers.retain(|n| used.insert(*n));
            monitors.insert(name.clone(), numbers);
        }
    }
    monitors
}

fn workspaces(prefs: &toml::Table) -> String {
    let mut monitors = workspace_monitors(prefs);
    let primary = crate::prefs::text(prefs, "primary_monitor", "");
    // An explicit workspace assignment takes precedence over the primary default.
    if !primary.is_empty() && !monitors.values().any(|numbers| numbers.contains(&1)) {
        monitors.entry(primary).or_default().insert(0, 1);
    }
    let mut rules = String::new();
    for (monitor, numbers) in monitors {
        for (i, number) in numbers.iter().enumerate() {
            let default = if i == 0 { ", default = true" } else { "" };
            rules.push_str(&format!("hl.workspace_rule({{ workspace = \"{number}\", monitor = {}{default} }})\n", lua_str(&monitor)));
        }
    }
    if let Some(table) = prefs.get("hypr_workspace_layouts").and_then(toml::Value::as_table) {
        for (id, mode) in table {
            if let (Ok(id), Some(mode)) = (id.parse::<u32>(), mode.as_str())
                && id > 0 && id <= i32::MAX as u32
            {
                rules.push_str(&format!("hl.workspace_rule({{ workspace = \"{id}\", layout = {} }})\n", lua_str(layout(mode))));
            }
        }
    }
    let always = prefs.get("spaces_always").and_then(toml::Value::as_integer).unwrap_or(0).clamp(0, 10);
    for number in 1..=always {
        rules.push_str(&format!("hl.workspace_rule({{ workspace = \"{number}\", persistent = true }})\n"));
    }
    fill(WORKSPACES, &[("rules", &rules)])
}

fn primary(prefs: &toml::Table) -> String {
    let name = crate::prefs::text(prefs, "primary_monitor", "");
    let mut text = String::from("-- Primary XWayland output from Digit Settings. Requires xrandr.\n");
    if prefs.contains_key("primary_monitor") {
        // hl.exec_cmd uses a shell. Quote independently of the Lua string literal.
        let quoted = format!("'{}'", name.replace('\'', "'\\''"));
        let command = if name.is_empty() { "xrandr --noprimary".to_string() } else { format!("xrandr --output {quoted} --primary") };
        let command = lua_str(&command);
        text.push_str(&format!("local function primary()\n    hl.exec_cmd({command})\nend\nhl.on(\"hyprland.start\", primary)\nhl.on(\"config.reloaded\", primary)\nhl.on(\"monitor.layout_changed\", primary)\n"));
    }
    text
}

/// Corner radius for windows, following Settings > Desktop > Corners like the rest of digit.
pub(crate) fn rounding() -> i64 {
    let round = crate::style::roundness(crate::prefs::number(&crate::prefs::read(), "ui_round", 1.0));
    (14.0 * round).round() as i64
}


/// digit-base.lua: what the config needs to be usable on its own: input, layouts, gestures,
/// environment.
fn base() -> String {
    let enabled = nvidia_env();
    let gpu = NVIDIA_ENV.iter().filter(|_| enabled).map(|(k, v)| format!("hl.env(\"{k}\", \"{v}\")\n")).collect::<String>();
    base_with(&crate::prefs::read(), &gpu)
}

fn base_with(prefs: &toml::Table, gpu: &str) -> String {
    let qt = if crate::prefs::flag(prefs, "theme_qt", false) { "hl.env(\"QT_QPA_PLATFORMTHEME\", \"qt6ct\")" } else { "" };
    fill(BASE, &[("gpu", gpu), ("cursor", &crate::cursors::hypr(prefs)), ("qt", qt)])
}

/// What the NVIDIA driver needs for hardware video (screen sharing, players) and GLX apps.
pub(crate) const NVIDIA_ENV: [(&str, &str); 3] = [("LIBVA_DRIVER_NAME", "nvidia"), ("__GLX_VENDOR_LIBRARY_NAME", "nvidia"), ("NVD_BACKEND", "direct")];

/// Whether the NVIDIA driver is loaded, so Settings can offer the variables.
pub fn nvidia() -> bool {
    Path::new("/sys/module/nvidia_drm").exists()
}

/// Whether the user asked for the NVIDIA variables, in Settings or with --nvidia-env.
pub(crate) fn nvidia_env() -> bool {
    crate::prefs::flag(&crate::prefs::read(), "nvidia_env", false)
}

/// Settings > Compositor, as Lua: every value, with digit's defaults for the ones never changed.
fn compositor() -> String {
    crate::motion::refresh();
    crate::effects::invalidate();
    compositor_with(&crate::prefs::read(), crate::motion::reduced(), crate::effects::reduced())
}

/// The windows of games: gamescope, Steam's and what runs in Wine.
const GAMES: &str = "^(gamescope|steam_app_.*|.*\\.exe)$";

fn compositor_with(t: &toml::Table, motion: bool, reduced: bool) -> String {
    // Compositor animations off under Motion and effects stills the compositor like Reduce motion.
    let motion = motion || !crate::prefs::flag(t, "compositor_motion", true);
    let pick = |key: &str| t.get(&format!("hypr_{key}")).cloned();
    let text = |key: &str, def: &str| pick(key).and_then(|v| v.as_str().map(str::to_string)).or_else(|| Some(def.to_string()));
    let num = |key: &str, def: f64| pick(key).and_then(|v| v.as_float().or_else(|| v.as_integer().map(|i| i as f64))).or(Some(def));
    let flag = |key: &str, def: bool| pick(key).and_then(|v| v.as_bool()).or(Some(def));
    let int = |v: f64| format!("{}", v.round() as i64);
    let mut input = Vec::new();
    let mut touch = Vec::new();
    let mut general = Vec::new();
    let (layouts, variants) = crate::xkb::joined(&crate::xkb::chosen(t));
    input.push(format!("kb_layout = {}", lua_str(&layouts)));
    input.push(format!("kb_variant = {}", lua_str(&variants)));
    let switch = crate::xkb::switch(t);
    let caps = text("caps", "normal");
    if switch.is_some() || caps.is_some() {
        let mut opts: Vec<String> = Vec::new();
        let caps = match caps.as_deref() {
            Some("escape") => Some("caps:escape"),
            Some("ctrl") => Some("ctrl:nocaps"),
            Some("swapescape") => Some("caps:swapescape"),
            _ => None,
        };
        opts.extend(caps.into_iter().chain(switch).map(str::to_string));
        input.push(format!("kb_options = {}", lua_str(&opts.join(","))));
    }
    if let Some(v) = num("repeat_delay", 300.0) {
        input.push(format!("repeat_delay = {}", int(v)));
    }
    if let Some(v) = num("repeat_rate", 30.0) {
        input.push(format!("repeat_rate = {}", int(v)));
    }
    if let Some(v) = num("sensitivity", 0.0) {
        input.push(format!("sensitivity = {:.2}", v.clamp(-1.0, 1.0)));
    }
    if let Some(v) = text("accel", "adaptive") {
        input.push(format!("accel_profile = {}", lua_str(&v)));
    }
    if let Some(v) = flag("mouse_natural", false) {
        input.push(format!("natural_scroll = {v}"));
    }
    if let Some(v) = flag("follow_mouse", true) {
        input.push(format!("follow_mouse = {}", if v { 1 } else { 0 }));
    }
    if let Some(v) = flag("touch_natural", true) {
        touch.push(format!("natural_scroll = {v}"));
    }
    if let Some(v) = flag("tap", true) {
        touch.push(format!("tap_to_click = {v}"));
    }
    if !touch.is_empty() {
        input.push(format!("touchpad = {{ {} }}", touch.join(", ")));
    }
    general.push(format!("layout = {}", lua_str(tiled_layout(t))));
    // Fullscreen windows that ask to tear (games with vsync off), or that a window rule lets.
    general.push(format!("allow_tearing = {}", crate::prefs::flag(t, "hypr_tearing", false)));
    if let Some(v) = num("gaps_in", 4.0) {
        general.push(format!("gaps_in = {}", int(v)));
    }
    if let Some(v) = num("gaps_out", 8.0) {
        general.push(format!("gaps_out = {}", int(v)));
    }
    if let Some(v) = num("border", 2.0) {
        general.push(format!("border_size = {}", int(v)));
    }
    // The focused window's border: digit's accent, or the plain grey of digit's default look.
    let colors = t.get("border_color").and_then(|v| v.as_str().map(str::to_string)).or_else(|| Some("accent".to_string()));
    if let Some(c) = colors {
        let (active, inactive) = if c == "default" {
            ("rgba(595959ff)".to_string(), "rgba(5959591a)".to_string())
        } else {
            (format!("rgba({}ff)", crate::niriconf::accent().trim_start_matches('#')), "rgba(ffffff14)".to_string())
        };
        general.push(format!("col = {{ active_border = {}, inactive_border = {} }}", lua_str(&active), lua_str(&inactive)));
    }
    let mut decoration = Vec::new();
    // Reduced effects switch the compositor's shadows and blur off too.
    let flag = |key: &str, def: bool| if reduced && (key == "shadow" || key == "blur") { Some(false) } else { flag(key, def) };
    if let Some(on) = flag("shadow", true) {
        let range = match text("shadow_size", "medium").as_deref() {
            Some("soft") => 8,
            Some("large") => 24,
            _ => 14,
        };
        decoration.push(format!("shadow = {{ enabled = {on}, range = {range}, render_power = 3, color = 0x66000000 }}"));
    }
    if let Some(on) = flag("blur", false) {
        let (size, passes) = match text("blur_strength", "medium").as_deref() {
            Some("light") => (4, 2),
            Some("strong") => (12, 4),
            _ => (8, 3),
        };
        decoration.push(format!("blur = {{ enabled = {on}, size = {size}, passes = {passes} }}"));
    }
    let mut out = String::from("-- Settings > Compositor\n");
    let mut sections = vec![format!("    animations = {{ enabled = {} }},", !motion)];
    // Super and the wheel step through workspaces: one step per notch, no faster than niri allows
    // (its suggested wheel cooldown), instead of Hyprland's slower default of 300 ms.
    sections.push("    binds = { scroll_event_delay = 150 },".to_string());
    // A full-screen app that asks for HDR or wide color switches the display only when the user
    // allowed it in Displays (which needs a display in 10-bit color). Hyprland's own default
    // switches an 8-bit display too, then warns that wide color is on without 10-bit.
    // Direct scanout: a full-screen window's picture goes straight to the display. With 2 only
    // that of a window known as a game, which most don't say they are: see GAMES.
    let scanout = match text("scanout", "off").as_deref() {
        Some("games") => 2,
        Some("always") => 1,
        _ => 0,
    };
    sections.push(format!("    render = {{ cm_auto_hdr = {}, direct_scanout = {scanout} }},", i32::from(crate::prefs::flag(t, "hdr_fullscreen", false))));
    if !input.is_empty() {
        sections.push(format!("    input = {{\n{}\n    }},", input.iter().map(|l| format!("        {l},")).collect::<Vec<_>>().join("\n")));
    }
    if !general.is_empty() {
        sections.push(format!("    general = {{\n{}\n    }},", general.iter().map(|l| format!("        {l},")).collect::<Vec<_>>().join("\n")));
    }
    if !decoration.is_empty() {
        sections.push(format!("    decoration = {{\n{}\n    }},", decoration.iter().map(|l| format!("        {l},")).collect::<Vec<_>>().join("\n")));
    }
    if !sections.is_empty() {
        out.push_str(&format!("hl.config({{\n{}\n}})\n", sections.join("\n")));
    }
    if scanout == 2 {
        out.push_str(&format!("hl.window_rule({{ name = \"digit-games\", match = {{ class = {} }}, content = \"game\" }})\n", lua_str(GAMES)));
    }
    // Motion: how windows open and close, and which way workspaces slide.
    let enabled = !motion;
    let windows = text("window_anim", "popin");
    let spaces = text("workspace_anim", "vertical");
    let (key, default) = crate::prefs::HYPR_SPRINGS;
    let springs = crate::prefs::flag(t, key, default);
    let (opens, switches) = if springs { ("spring = \"spring240\"", "spring = \"spring350\"") } else { ("bezier = \"md3_decel\"", "bezier = \"md3_standard\"") };
    // "none" turns that one animation off and leaves the rest moving. The curves and springs are
    // digit-decorations.lua's.
    if springs {
        out.push_str(&format!("hl.animation({{ leaf = \"windows\", enabled = {enabled}, speed = 3 * pace, spring = \"spring280\" }})\n"));
    }
    if let Some(w) = windows {
        let on = enabled && w != "none";
        let style = if w == "slide" { "slide" } else { "popin 85%" };
        out.push_str(&format!("hl.animation({{ leaf = \"windowsIn\", enabled = {on}, speed = 3 * pace, {opens}, style = \"{style}\" }})\n"));
        out.push_str(&format!("hl.animation({{ leaf = \"windowsOut\", enabled = {on}, speed = 3 * pace, bezier = \"md3_accel\", style = \"{style}\" }})\n"));
    }
    if let Some(sp) = spaces {
        let on = enabled && sp != "none";
        let style = workspace_style(&sp);
        out.push_str(&format!("hl.animation({{ leaf = \"workspaces\", enabled = {on}, speed = 3 * pace, {switches}, style = \"{style}\" }})\n"));
    }
    if flag("gesture", true) == Some(true) {
        out.push_str("-- Three fingers sideways switch workspaces.\nhl.gesture({ fingers = 3, direction = \"horizontal\", action = \"workspace\" })\n");
    }
    out
}

/// Hyprland's style for a Switching workspaces choice: a plain slide, or one that fades as it goes.
fn workspace_style(choice: &str) -> &'static str {
    match choice {
        "horizontal" => "slide",
        "horizontal_fade" => "slidefade 20%",
        "vertical_fade" => "slidefadevert 20%",
        _ => "slidevert",
    }
}

/// digit-decorations.lua: gaps, borders, corners, shadows and motion of windows. The corner
/// radius follows digit's Corners setting.
fn decorations() -> String {
    // Everything in the file takes about 300 ms.
    let pace = format!("{:.3}", crate::motion::Speed::read(&crate::prefs::read()).takes(300.0) / 300.0);
    fill(DECORATIONS, &[("rounding", &rounding().to_string()), ("pace", &pace), ("settings", &compositor())])
}

pub(crate) fn write_if_changed(path: &Path, body: &str) -> std::io::Result<bool> {
    if std::fs::read_to_string(path).is_ok_and(|old| old == body) {
        return Ok(false);
    }
    if let Some(d) = path.parent() {
        std::fs::create_dir_all(d)?;
    }
    crate::atomic::write(path, body)?;
    Ok(true)
}

/// Rewrites digit's folder from digit's settings. Display geometry is only created when
/// missing; workspace assignments are regenerated from connector-keyed preferences.
pub fn sync() -> Result<bool, String> {
    if !installed() {
        return Ok(false);
    }
    crate::setup::generate(&hypr(), false, generate)
}

fn generate(root: &std::path::Path) -> Result<bool, String> {
    let d = root.join("digit");
    let mut changed = crate::setup::entry(root, "hyprland.lua", MAIN, "user.lua", "--")?;
    let e = |e: std::io::Error| format!("Could not write {}: {e}", d.display());
    let binds = shortcuts();
    changed |= write_if_changed(&d.join("init.lua"), INIT).map_err(e)?;
    changed |= write_if_changed(&d.join("digit-autostart.lua"), &autostart()).map_err(e)?;
    let rules = format!("{RULES}{}", crate::winrules::lua(&crate::winrules::read(&crate::prefs::read())));
    changed |= write_if_changed(&d.join("digit-rules.lua"), &rules).map_err(e)?;
    changed |= write_if_changed(&d.join("digit-keybinds.lua"), &render_keybinds(&binds)).map_err(e)?;
    changed |= write_if_changed(&d.join("digit-base.lua"), &base()).map_err(e)?;
    changed |= write_if_changed(&d.join("digit-decorations.lua"), &decorations()).map_err(e)?;
    let prefs = crate::prefs::read();
    changed |= write_if_changed(&d.join("digit-primary.lua"), &primary(&prefs)).map_err(e)?;
    let workspaces_path = d.join("digit-workspaces.lua");
    let managed = std::fs::read_to_string(&workspaces_path).is_ok_and(|text| text.starts_with(WORKSPACES.lines().next().unwrap_or_default()));
    if prefs.contains_key("spaces_always") || prefs.contains_key("monitor_workspaces") || prefs.contains_key("primary_monitor") || prefs.contains_key("hypr_workspace_layouts") || managed || !workspaces_path.exists() {
        changed |= write_if_changed(&workspaces_path, &workspaces(&prefs)).map_err(e)?;
    }
    let monitors_path = d.join("digit-monitors.lua");
    if !monitors_path.exists() {
        changed |= write_if_changed(&monitors_path, MONITORS).map_err(e)?;
    }
    Ok(changed)
}

/// Shortcuts in effect, as far as Hyprland can do them.
pub fn shortcuts() -> Vec<Bind> {
    keybinds::effective().into_iter().filter(supports).collect()
}

fn run(argv: &[&str]) -> Option<String> {
    std::process::Command::new(argv[0]).args(&argv[1..]).output().ok().filter(|o| o.status.success()).map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
}

/// Prepares the session without a display or compositor reload.
pub fn prepare() -> Result<(), String> {
    crate::setup::generate(&hypr(), true, generate).map(|_| ())
}

/// Lets every key reach the focused app while Settings records a shortcut (`on`), or goes back
/// to the normal shortcuts.
pub fn capture(on: bool) {
    if !installed() { return; }
    let map = if on { "digit-capture" } else { "reset" };
    let _ = run(&["hyprctl", "eval", &format!("hl.dispatch(hl.dsp.submap(\"{map}\"))")]);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lua_strings_keep_every_character_and_never_end_early() {
        let nasty = "a\"b\\c\nd\re\tf\u{0}g\u{7f}h]]i\u{1}9é";
        let lit = lua_str(nasty);
        assert!(!lit.chars().any(|c| c.is_ascii_control()));
        if let Ok(out) = std::process::Command::new("lua").args(["-e", &format!("io.write({lit})")]).output() {
            assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
            assert_eq!(out.stdout, nasty.as_bytes());
        }
    }

    #[test]
    fn persistent_workspaces_are_numeric_bounded_and_removed_when_off() {
        for (value, count) in [(0, 0), (-1, 0), (2, 2), (10, 10), (99, 10)] {
            let prefs = format!("spaces_always = {value}").parse().unwrap();
            let rendered = workspaces(&prefs);
            assert_eq!(rendered.matches("persistent = true").count(), count);
            for number in 1..=count {
                assert!(rendered.lines().any(|line| line == format!("hl.workspace_rule({{ workspace = \"{number}\", persistent = true }})")));
            }
        }
        assert!(!workspaces(&toml::Table::new()).contains("persistent"));
        let prefs = "spaces_always = 2\n[monitor_workspaces]\nDP-1 = [1]\n[hypr_workspace_layouts]\n1 = 'master'".parse().unwrap();
        let rendered = workspaces(&prefs);
        assert!(rendered.contains("monitor = \"DP-1\", default = true"));
        assert!(rendered.contains("layout = \"master\""));
        assert_eq!(rendered.matches("persistent = true").count(), 2);
    }

    #[test]
    fn qt_environment_is_opt_in() {
        assert!(!base_with(&toml::Table::new(), "").contains("QT_QPA_PLATFORMTHEME"));
        assert!(base_with(&"theme_qt = true".parse().unwrap(), "").contains("hl.env(\"QT_QPA_PLATFORMTHEME\", \"qt6ct\")"));
    }

    #[test]
    fn super_alone_binds_either_super_key_on_release_and_niri_leaves_it_out() {
        let mut launcher = keybinds::defaults().into_iter().find(|b| b.id == "launcher").unwrap();
        launcher.id = "custom-0".into();
        launcher.keys = "SUPER".into();
        let rendered = render_keybinds_with(std::slice::from_ref(&launcher), false);
        let lines: Vec<&str> = rendered.lines().filter(|l| l.starts_with("bind(")).collect();
        assert_eq!(lines.len(), 2);
        for (line, key) in lines.iter().zip(["Super_L", "Super_R"]) {
            assert!(line.starts_with(&format!("bind(\"{key}\", ")) && line.ends_with(", { release = true }) -- Spotlight"), "{line}");
        }
        assert!(!crate::niriconf::render_keybinds(std::slice::from_ref(&launcher)).contains("launcher"));
    }

    #[test]
    fn minimize_uses_a_native_silent_move_and_is_unsupported_on_niri() {
        let binds = keybinds::defaults();
        let minimize = binds.iter().find(|b| b.id == "minimize").unwrap();
        assert!(supports(minimize));
        let rendered = render_keybinds(std::slice::from_ref(minimize));
        assert!(rendered.lines().any(|line| line == "bind(\"SUPER + M\", aimed(\"minimize\", hl.dsp.window.move({ workspace = \"special:minimized\", follow = false }))) -- Minimize window"));
        assert!(!crate::niriconf::supports(minimize));
        assert_eq!(crate::niriconf::render_keybinds(&binds), crate::niriconf::render_keybinds(&binds.into_iter().filter(|b| b.id != "minimize").collect::<Vec<_>>()));
    }

    #[test]
    fn each_animation_can_be_none_and_workspaces_fade_only_when_chosen() {
        let leaf = |s: &str, leaf: &str| s.lines().find(|l| l.contains(&format!("leaf = \"{leaf}\""))).unwrap().to_string();
        for (choice, style) in [("vertical", "slidevert"), ("horizontal", "slide"), ("vertical_fade", "slidefadevert 20%"), ("horizontal_fade", "slidefade 20%")] {
            let out = compositor_with(&format!("hypr_workspace_anim = '{choice}'").parse().unwrap(), false, false);
            assert!(leaf(&out, "workspaces").contains(&format!("enabled = true, speed = 3 * pace, bezier = \"md3_standard\", style = \"{style}\"")));
        }
        let out = compositor_with(&"hypr_workspace_anim = 'none'".parse().unwrap(), false, false);
        assert!(leaf(&out, "workspaces").contains("enabled = false"));
        assert!(leaf(&out, "windowsIn").contains("enabled = true"));
        assert!(out.contains("animations = { enabled = true }"));
        let out = compositor_with(&"hypr_window_anim = 'none'".parse().unwrap(), false, false);
        assert!(leaf(&out, "windowsIn").contains("enabled = false") && leaf(&out, "windowsOut").contains("enabled = false"));
        assert!(leaf(&out, "workspaces").contains("enabled = true"));
    }

    #[test]
    fn every_curve_and_spring_an_animation_names_is_made_before_it() {
        let with = |prefs: &str| compositor_with(&prefs.parse().unwrap(), false, false);
        let (curves, springs) = (with(""), with("hypr_springs = true"));
        assert!(!curves.contains("spring = ") && springs.matches("spring = ").count() == 3, "springs are a choice");
        assert!(with("hypr_springs = true\ncompositor_motion = false").lines().filter(|l| l.starts_with("hl.animation(")).all(|l| l.contains("enabled = false")));
        let full = fill(DECORATIONS, &[("rounding", "20"), ("pace", "1"), ("settings", &(curves + &springs))]);
        let quoted = |line: &str, after: &str| line.split_once(after).and_then(|(_, rest)| rest.split('"').next()).map(str::to_string);
        let mut made = vec!["default".to_string()];
        for line in full.lines() {
            made.extend(quoted(line, "hl.curve(\"").or_else(|| line.strip_prefix("spring(\"").and_then(|l| l.split('"').next()).map(str::to_string)));
            if line.starts_with("hl.animation(") {
                let name = quoted(line, "bezier = \"").or_else(|| quoted(line, "spring = \"")).unwrap();
                assert!(made.contains(&name), "{line}");
                assert!(line.contains(" * pace, "), "at the chosen speed: {line}");
            }
        }
    }

    #[test]
    fn layouts_keep_their_variants_and_one_alone_has_no_switch_keys() {
        let two = compositor_with(&"hypr_kb_layout = 'us, tr'\nhypr_kb_variant = ',f'\nhypr_layout_switch = 'caps'".parse().unwrap(), false, false);
        assert!(two.contains("kb_layout = \"us,tr\"") && two.contains("kb_variant = \",f\"") && two.contains("grp:caps_toggle"), "{two}");
        assert!(!compositor_with(&"hypr_layout_switch = 'caps'".parse().unwrap(), false, false).contains("grp:"));
    }

    #[test]
    fn compositor_animations_off_stills_hyprland_like_reduce_motion() {
        let t: toml::Table = "compositor_motion = false\nhypr_window_anim = 'slide'".parse().unwrap();
        let out = compositor_with(&t, false, false);
        assert!(out.contains("animations = { enabled = false }"));
        assert!(out.lines().filter(|l| l.starts_with("hl.animation(")).all(|l| l.contains("enabled = false")));
        assert!(compositor_with(&"compositor_motion = true".parse().unwrap(), false, false).contains("animations = { enabled = true }"));
    }

    #[test]
    fn direct_scanout_is_off_for_games_or_always() {
        let of = |s: &str| compositor_with(&s.parse().unwrap(), false, false);
        assert!(of("").contains("direct_scanout = 0") && !of("").contains("content ="));
        assert!(of("hypr_scanout = 'always'").contains("direct_scanout = 1"));
        let games = of("hypr_scanout = 'games'");
        assert!(games.contains("direct_scanout = 2") && games.contains("content = \"game\"") && games.contains("gamescope"));
    }

    #[test]
    fn tearing_stays_off_until_it_is_allowed() {
        assert!(compositor_with(&toml::Table::new(), false, false).contains("allow_tearing = false"));
        assert!(compositor_with(&"hypr_tearing = true".parse().unwrap(), false, false).contains("allow_tearing = true"));
    }

    #[test]
    fn reduced_motion_disables_all_animations_without_changing_stored_choices() {
        for windows in ["popin", "slide"] {
            for spaces in ["vertical", "horizontal"] {
                let t: toml::Table = format!("reduce_motion = true\nreduced_effects = false\nhypr_window_anim = '{windows}'\nhypr_workspace_anim = '{spaces}'").parse().unwrap();
                let stored = toml::to_string(&t).unwrap();
                let rendered = compositor_with(&t, crate::effects::effective(&t, "reduce_motion", false), false);
                assert!(rendered.contains("animations = { enabled = false }"));
                assert_eq!(rendered.lines().filter(|l| l.starts_with("hl.animation(")).count(), 3);
                assert!(rendered.lines().filter(|l| l.starts_with("hl.animation(")).all(|l| l.contains("enabled = false")));
                // The master follows the template defaults, including layers and fades.
                let full = fill(DECORATIONS, &[("rounding", "20"), ("pace", "1"), ("settings", &rendered)]);
                assert!(!full.contains("{{"));
                assert!(full.rfind("animations = { enabled = false }").unwrap() > full.rfind("leaf = \"layersOut\"").unwrap());
                let restored = compositor_with(&t, false, false);
                assert!(restored.contains("animations = { enabled = true }"));
                assert!(restored.contains(if windows == "slide" { "style = \"slide\"" } else { "style = \"popin 85%\"" }));
                assert!(restored.contains(if spaces == "horizontal" { "style = \"slide\"" } else { "style = \"slidevert\"" }));
                assert_eq!(toml::to_string(&t).unwrap(), stored, "config.toml choices stay stored");
            }
        }
    }

    #[test]
    fn effects_never_change_hyprland_motion() {
        let t = "hypr_blur = true\nhypr_shadow = true".parse().unwrap();
        for motion in [false, true] {
            let normal = compositor_with(&t, motion, false);
            let reduced = compositor_with(&t, motion, true);
            let animation_lines = |s: &str| s.lines().filter(|l| l.contains("animations =") || l.starts_with("hl.animation(")).map(str::to_string).collect::<Vec<_>>();
            assert_eq!(animation_lines(&normal), animation_lines(&reduced));
            assert!(reduced.contains("shadow = { enabled = false"));
            assert!(reduced.contains("blur = { enabled = false"));
            assert!(normal.contains("shadow = { enabled = true"));
            assert!(normal.contains("blur = { enabled = true"));
        }
    }

    #[test]
    fn the_stored_layout_and_each_workspace_layout_render() {
        let prefs = "hypr_tiling = 'master'\n[hypr_workspace_layouts]\n1 = 'master'\n2 = 'scrolling'\n0 = 'master'\nbad = 'master'".parse().unwrap();
        assert_eq!(LAYOUTS.iter().map(|l| l.0).collect::<Vec<_>>(), ["dwindle", "master", "scrolling"]);
        assert_eq!(tiled_layout(&prefs), "master");
        assert!(compositor_with(&prefs, false, false).contains("layout = \"master\""));
        let rendered = workspaces(&prefs);
        assert!(rendered.contains("workspace = \"1\", layout = \"master\""));
        assert!(rendered.contains("workspace = \"2\", layout = \"scrolling\""));
        assert_eq!(rendered.matches("hl.workspace_rule(").count(), 2);
        assert_eq!(tiled_layout(&"hypr_tiling = 'unknown'".parse().unwrap()), "dwindle");
        assert!(MAIN.find("require(\"digit\")").unwrap() < MAIN.find("require(\"user\")").unwrap());
    }

    #[test]
    fn floating_module_bindings_use_native_actions_or_are_unsupported() {
        let binds = keybinds::defaults();
        let rendered = render_keybinds(&binds);
        assert!(rendered.contains("hl.dsp.window.float({ action = \"toggle\" })"));
        assert!(rendered.contains("bind(\"SUPER + mouse:272\", hl.dsp.window.drag(), { mouse = true })"));
        // Toward the workspaces, digit's own helper moves the window; the other way, Hyprland.
        for direction in ["left", "right", "up", "down"] {
            assert!(rendered.contains(&format!("hl.dsp.window.move({{ direction = \"{direction}\" }})")) || rendered.contains(&format!("move_toward(\"{direction}\"")));
        }
        assert!(rendered.contains("scrolling = hl.dsp.layout(\"swapcol l\")"));
        for step in ["+1", "-1"] {
            assert!(rendered.contains(&format!("hl.dsp.window.move({{ monitor = \"{step}\" }})")));
        }
        for b in binds.iter().filter(|b| matches!(b.act, Act::Window(Win::Snap(_)))) {
            assert_eq!(action(b, false), None);
            assert!(!supports(b));
            assert!(!crate::niriconf::supports(b));
            assert!(!rendered.contains(&format!("bind({},", lua_str(&b.keys))));
        }
    }

    #[test]
    fn window_shortcuts_are_for_the_overview_while_it_is_open() {
        let rendered = render_keybinds(&keybinds::defaults());
        assert!(rendered.contains("bind(\"SUPER + Q\", aimed(\"close\", hl.dsp.window.close()))"));
        assert!(rendered.contains("/digitctl key window \" .. id"));
        // It follows the compositor to another workspace by itself, and the mouse's are Hyprland's.
        assert!(rendered.contains("bind(\"SUPER + 1\", hl.dsp.focus({ workspace = 1 }))"));
        for b in keybinds::defaults() {
            let Act::Window(w) = b.act else { continue };
            assert_eq!(keybinds::window(&b.id), Some(w));
            assert_eq!(rendered.contains(&format!("aimed(\"{}\", ", b.id)), w.aims() && supports(&b) && !b.keys.is_empty(), "{}", b.id);
        }
    }

    #[test]
    fn generated_lua_syntax() {
        use std::process::Command;
        let root = std::env::temp_dir().join(format!("digit-hypr-lua-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        for (name, body) in [("init.lua", INIT.to_string()), ("keybinds.lua", render_keybinds(&keybinds::defaults())), ("workspaces.lua", workspaces(&toml::Table::new()))] {
            let path = root.join(name);
            std::fs::write(&path, body).unwrap();
            if Command::new("luac").arg("-v").output().is_ok_and(|o| o.status.success()) {
                let output = Command::new("luac").arg("-p").arg(&path).output().unwrap();
                assert!(output.status.success(), "{name}: {}", String::from_utf8_lossy(&output.stderr));
            } else if Command::new("lua").arg("-v").output().is_ok_and(|o| o.status.success()) {
                let output = Command::new("lua").args(["-e", "assert(loadfile(arg[0])); os.exit(0)"]).arg(&path).output().unwrap();
                assert!(output.status.success(), "{name}: {}", String::from_utf8_lossy(&output.stderr));
            } else {
                eprintln!("Skipping Lua syntax check: lua and luac are not installed");
            }
        }
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn pseudotile_default_renders_only_for_hyprland_without_key_conflicts() {
        let binds = keybinds::defaults();
        let pseudo = binds.iter().find(|b| b.id == "pseudo").unwrap();
        assert_eq!(pseudo.group, "Windows");
        assert_eq!(pseudo.label, "Pseudotile the window");
        assert_eq!(pseudo.keys, "SUPER + SHIFT + V");
        assert_eq!(pseudo.act, Act::Window(Win::Pseudo));
        assert_eq!(binds.iter().filter(|b| keybinds::normalize(&b.keys) == keybinds::normalize(&pseudo.keys)).count(), 1);
        assert!(supports(pseudo));
        let rendered = render_keybinds(std::slice::from_ref(pseudo));
        assert!(rendered.lines().any(|line| line == "bind(\"SUPER + SHIFT + V\", aimed(\"pseudo\", hl.dsp.window.pseudo())) -- Pseudotile the window"));
        assert!(!crate::niriconf::supports(pseudo));
        assert!(!crate::niriconf::render_keybinds(std::slice::from_ref(pseudo)).contains("Super+Shift+V"));
    }

    #[test]
    fn workspace_rules_choose_the_lowest_default_and_keep_unplugged_connectors() {
        let prefs = "primary_monitor = 'DP-1'\n[monitor_workspaces]\nDP-1 = [5, 3, 3, 0, 11]\nHDMI-A-1 = [10, 7]\n".parse().unwrap();
        let rendered = workspaces(&prefs);
        assert!(rendered.contains("workspace = \"1\", monitor = \"DP-1\", default = true"));
        assert!(rendered.contains("workspace = \"3\", monitor = \"DP-1\" })"));
        assert!(rendered.contains("workspace = \"7\", monitor = \"HDMI-A-1\", default = true"));
        assert!(rendered.contains("workspace = \"10\", monitor = \"HDMI-A-1\" })"));
        assert_eq!(rendered.matches("hl.workspace_rule(").count(), 5);
        assert_eq!(rendered.matches("default = true").count(), 2);
    }

    #[test]
    fn explicit_workspace_one_overrides_primary_and_duplicates_have_one_home() {
        let prefs = "primary_monitor = 'HDMI-A-1'\n[monitor_workspaces]\nDP-1 = [1, 2]\nHDMI-A-1 = [2, 4]\n".parse().unwrap();
        let rendered = workspaces(&prefs);
        assert_eq!(rendered.matches("workspace = \"1\"").count(), 1);
        assert_eq!(rendered.matches("workspace = \"2\"").count(), 1);
        assert!(rendered.contains("workspace = \"1\", monitor = \"DP-1\", default = true"));
        assert!(rendered.contains("workspace = \"4\", monitor = \"HDMI-A-1\", default = true"));
    }

    #[test]
    fn automatic_primary_generates_no_rules_or_commands() {
        let prefs = toml::Table::new();
        assert!(!workspaces(&prefs).contains("hl.workspace_rule("));
        assert!(!primary(&prefs).contains("hl.exec_cmd("));
    }

    #[test]
    fn clearing_primary_removes_workspace_one_and_resets_xwayland_primary() {
        let prefs = "primary_monitor = ''".parse().unwrap();
        assert!(!workspaces(&prefs).contains("hl.workspace_rule("));
        assert!(primary(&prefs).contains("hl.exec_cmd(\"xrandr --noprimary\")"));
    }

    #[test]
    fn primary_command_quotes_connector_for_both_lua_and_the_shell() {
        let mut prefs = toml::Table::new();
        prefs.insert("primary_monitor".into(), toml::Value::String("DP-'\"$(touch /tmp/never)".into()));
        let rendered = primary(&prefs);
        let command = "xrandr --output 'DP-'\\''\"$(touch /tmp/never)' --primary";
        assert!(rendered.contains(&format!("hl.exec_cmd({})", lua_str(command))));
        for event in ["hyprland.start", "config.reloaded", "monitor.layout_changed"] {
            assert!(rendered.contains(&format!("hl.on(\"{event}\", primary)")));
        }
    }

    #[test]
    fn workspace_connectors_are_lua_strings() {
        let prefs = "[monitor_workspaces]\n'DP-\"1' = [2]\n".parse().unwrap();
        assert!(workspaces(&prefs).contains("monitor = \"DP-\\\"1\", default = true"));
    }

    #[test]
    fn workspaces_are_reached_the_way_they_lie() {
        let binds: Vec<_> = keybinds::defaults().into_iter().filter(|b| b.id.starts_with("focus-") || b.id.starts_with("move-") || b.id.starts_with("workspace-") || b.id.starts_with("to-workspace-")).collect();
        let stacked = render_keybinds_with(&binds, false);
        assert!(stacked.contains("bind(\"SUPER + SHIFT + DOWN\", aimed(\"move-down\", move_toward(\"down\", 1)))"));
        assert!(stacked.contains("bind(\"SUPER + LEFT\", aimed(\"focus-left\", per_layout({ default = focus_toward(\"left\"), scrolling = hl.dsp.layout(\"focus l\") })))"));
        assert!(stacked.contains("bind(\"SUPER + SHIFT + LEFT\", aimed(\"move-left\", per_layout({ default = hl.dsp.window.move({ direction = \"left\" }), scrolling = hl.dsp.layout(\"swapcol l\") })))"));
        assert!(stacked.contains("bind(\"SUPER + PAGE_DOWN\", step_workspace(1))"));
        assert!(stacked.contains("bind(\"SUPER + SHIFT + PAGE_UP\", aimed(\"to-workspace-prev\", move_step_workspace(-1)))"));
        let across = render_keybinds_with(&binds, true);
        assert!(across.contains("bind(\"SUPER + LEFT\", aimed(\"focus-left\", per_layout({ default = focus_toward(\"left\", -1), scrolling = focus_or_workspace(hl.dsp.layout(\"focus l\"), -1) })))"));
        assert!(across.contains("bind(\"SUPER + SHIFT + RIGHT\", aimed(\"move-right\", per_layout({ default = move_toward(\"right\", 1), scrolling = move_or_workspace(hl.dsp.layout(\"swapcol r\"), 1) })))"));
        assert!(across.contains("bind(\"SUPER + UP\", aimed(\"focus-up\", focus_toward(\"up\")))"));
        // Special workspaces have no number: they are skipped, not indexed.
        assert!(stacked.contains("if ws.id then\n            taken[ws.id] = true"));
        assert!(stacked.contains("if ws.id and not ws.special and ws.id > 0"));
        // Every helper the binds call is defined before them.
        for helper in ["focus_or_workspace", "move_or_workspace", "step_workspace", "move_step_workspace", "focus_toward", "move_toward", "window_toward", "monitor_toward"] {
            assert!(stacked.find(&format!("local function {helper}(")).unwrap() < stacked.find("bind(\"").unwrap(), "{helper}");
        }
    }

    #[test]
    fn wheel_focus_and_window_defaults_render_to_hyprland_actions() {
        let binds: Vec<_> = keybinds::defaults().into_iter().filter(|b| matches!(b.id.as_str(), "focus-up" | "workspace-next" | "workspace-prev") || b.id.starts_with("window-")).collect();
        let rendered = render_keybinds_with(&binds, false);
        // The arrows focus, on to the workspace past the last window; the wheel steps workspaces.
        assert!(rendered.contains("bind(\"SUPER + UP\", aimed(\"focus-up\", focus_toward(\"up\", -1)))"));
        assert!(rendered.contains("bind(\"SUPER + mouse_up\", step_workspace(-1))"));
        assert!(rendered.contains("bind(\"SUPER + mouse_down\", step_workspace(1))"));
        assert!(compositor_with(&toml::Table::new(), false, false).contains("binds = { scroll_event_delay = 150 }"));
        // Full-screen HDR switching stays off until Displays turns it on.
        assert!(compositor_with(&toml::Table::new(), false, false).contains("render = { cm_auto_hdr = 0,"));
        let on: toml::Table = toml::from_str("hdr_fullscreen = true").unwrap();
        assert!(compositor_with(&on, false, false).contains("render = { cm_auto_hdr = 1,"));
        assert!(rendered.contains("bind(\"SUPER + SHIFT + mouse_down\", aimed(\"window-next\", per_layout({ default = hl.dsp.window.cycle_next({ next = true }), scrolling = hl.dsp.layout(\"focus r\") })))"));
        assert!(rendered.contains("bind(\"SUPER + SHIFT + mouse_up\", aimed(\"window-prev\", per_layout({ default = hl.dsp.window.cycle_next({ next = false }), scrolling = hl.dsp.layout(\"focus l\") })))"));
    }
}

/// Regenerates digit's files after a shortcut changed and has Hyprland pick them up.
pub fn apply() -> Result<(), String> {
    if sync()? {
        reload();
    }
    Ok(())
}

/// Asks a running Hyprland to read its config again.
pub fn reload() {
    if installed() && std::env::var_os("HYPRLAND_INSTANCE_SIGNATURE").is_some() {
        let _ = run(&["hyprctl", "reload"]);
    }
}
