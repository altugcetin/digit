<div align="center">

# digit

**A calm, fast desktop for Wayland.**
Written in Rust and GTK 4, running on Hyprland and niri.

![Rust](https://img.shields.io/badge/Rust-2024-black?logo=rust)
![GTK 4](https://img.shields.io/badge/GTK-4-black?logo=gtk)
![Wayland](https://img.shields.io/badge/Wayland-Hyprland%20%7C%20niri-black?logo=wayland)
![License](https://img.shields.io/badge/license-MIT-black)

</div>

Digit turns a tiling compositor into a complete desktop: a notch, a dock, a menu bar,
Spotlight, a lock screen and its own apps. Your compositor setup stays as it is; Digit
keeps its config in a separate login session.

## What's inside

| | |
| --- | --- |
| **Notch** | Clock, music, calls, live activities and notifications with actions |
| **Menu bar** | App menus with their own shortcuts, tray icons, status and a calendar |
| **Dock** | Magnification, badges and auto-hide |
| **Spotlight** | Apps, windows, files, math, clipboard and web search |
| **Control Center** | Wi-Fi, Bluetooth, Night Light, volume, power modes, batteries, weather |
| **Lock screen** | Password checked by PAM in a separate process; dims and locks on idle |
| **Recorder** | Screen recording, instant replay and streaming |
| **Apps** | Settings, Store (Flathub and your distro), Files and screenshots |

Colors follow your wallpaper, and GTK and Qt apps follow along.

## Install

**Arch Linux (AUR)**

```bash
yay -S digit-git
```

A compositor doesn't come with it, so name the one you want if you have neither:
`yay -S digit-git hyprland` or `yay -S digit-git niri`.

**Fedora** 44 or newer (COPR)

```bash
sudo dnf copr enable elrondforwin/digit
sudo dnf install digit-git
```

Hyprland comes with it when you have no compositor. For niri, run
`sudo dnf install digit-git niri` instead.

**openSUSE Tumbleweed** (COPR)

```bash
sudo zypper addrepo --refresh https://copr.fedorainfracloud.org/coprs/elrondforwin/digit-opensuse/repo/opensuse-tumbleweed/elrondforwin-digit-opensuse-opensuse-tumbleweed.repo
sudo zypper install digit-git
```

Zypper asks once whether to trust the repository's key: answer `a` (always). Hyprland comes
with it here too; for niri, run `sudo zypper install digit-git niri`.

Then log out and pick **Hyprland with Digit** or **niri with Digit** on the login screen.

### Building from source

1. Install what Digit needs to build and run. Swap `hyprland xdg-desktop-portal-hyprland`
   for `niri xdg-desktop-portal-gnome xwayland-satellite` if you prefer niri.

   **Arch Linux**

   ```bash
   sudo pacman -S --needed git base-devel rust gtk4 gtk4-layer-shell \
     wtype slurp playerctl upower polkit gvfs xdg-desktop-portal-gtk \
     hyprland xdg-desktop-portal-hyprland
   ```

   **Fedora** 44 or newer (Hyprland comes from a COPR; niri doesn't need the first line)

   ```bash
   sudo dnf copr enable lionheartp/Hyprland
   sudo dnf install git make gcc cargo gtk4-devel gtk4-layer-shell-devel wayland-devel \
     wtype slurp playerctl upower polkit gvfs xdg-desktop-portal-gtk \
     hyprland xdg-desktop-portal-hyprland
   ```

   **openSUSE Tumbleweed**

   ```bash
   sudo zypper install git make gcc cargo gtk4-devel gtk4-layer-shell-devel wayland-devel \
     wtype slurp playerctl upower polkit gvfs xdg-desktop-portal-gtk \
     hyprland xdg-desktop-portal-hyprland xwayland
   ```

2. Build it as your user, then install it to `/usr/local`:

   ```bash
   git clone https://github.com/altugcetin/digit.git
   cd digit
   make
   sudo make install
   ```

3. Log out and pick the Digit session on the login screen.

To update, run `git pull`, `make` and `sudo make install` again. `sudo make uninstall`
removes it. Optional packages, other folders and moving from the old `install.sh` are in
[docs/install.md](docs/install.md).

## Shortcuts

| Keys | Action |
| --- | --- |
| Alt+Space | Spotlight |
| Alt+C | Control Center |
| Alt+V | Clipboard history |
| Alt+, | Settings |
| Super+Space | Open the notch |
| Super+Tab | Workspaces |
| Super+E | Files |
| Super+L | Lock |
| Print | Screenshot an area |
| Super+Alt+R | Start or stop recording |

Every shortcut can be changed in Settings > Keyboard.

## Make it yours

### Settings

Open Settings with Alt+, (or search it in Spotlight). Every change applies right away,
with no restart or logout.

| Page | What you set there |
| --- | --- |
| **Appearance** | Light or dark, accent color, how round things are, glass surfaces |
| **Modes** | Profiles that change your accent, wallpaper, Do Not Disturb and more, by hand or on a schedule |
| **Desktop** | Wallpaper, desktop icons and clock, what the screen corners open |
| **Notch and menu bar** | Notch, Dynamic Island or bar, and what each panel shows |
| **Dock** | Size, magnification, position and auto-hide |
| **Keyboard** | Every shortcut, including the recorder's |
| **Compositor** | Gaps, borders, animations and window layouts |
| **Lock and power** | When displays turn off and the screen locks |

Pick a wallpaper with Super+W, and Digit builds its colors from it. GTK and Qt apps
follow those colors too.

### Modes

Open Control Center with Alt+C and unfold Modes. Each mode has a switch, and
**1 h** or **2 h** appear on hover to run it for a while. The tile itself turns
the last mode you used on or off. Only one mode runs at a time, and turning it off
brings your usual settings back.

In Settings > Modes, click a mode to unfold it. Changes save at once.

- **Appearance**: name, icon, accent (it also colors the icon) and wallpaper,
  chosen in the wallpaper picker.
- **While it's on**: Do Not Disturb with the apps still allowed through, Keep
  Awake, Night Light, the power mode and Dock favorites of its own. **Default**
  keeps your usual choice.
- **Turn on by itself**: on a schedule, on a Wi-Fi network or while an app has a
  window. Any one rule is enough. A choice you make by hand comes first, and an
  automatic mode you turn off stays off until its rules stop matching.

### Your own compositor config

Digit gives Hyprland and niri a config of their own in `~/.config/digit/`, so your
usual `~/.config/hypr` and `~/.config/niri` stay untouched. You can add your own lines
on top:

| Compositor | Your file |
| --- | --- |
| Hyprland | `~/.config/digit/hyprland/user.lua` |
| niri | `~/.config/digit/niri/user.kdl` |

These files load last, so they win over Digit's settings, and Digit never writes to
them. Everything else in that folder is regenerated from Settings, so edits there get
replaced.

### Hooks

Put executable scripts in `~/.config/digit/hooks/` to run your own things with the shell:

| File | Runs |
| --- | --- |
| `start` | when the shell starts, after the wallpaper is ready |
| `stop` | when the shell quits |
| `key` | for a shortcut action the shell doesn't handle, with the action as its argument |

### Command line

`digit msg` talks to the running shell, which is handy for scripts and your own key
bindings:

```bash
digitctl mode list
digitctl mode set work --duration 90m
digitctl mode toggle gaming
digitctl mode status          # active name and expiry in Unix seconds
digit msg control modes       # Control Center with the modes unfolded
digit msg control edit        # Control Center in its edit mode
digit msg notch edit          # the notch in its edit mode
digitctl mode wallpaper Gaming   # choose its wallpaper in the picker
digitctl mode off
digit msg dnd toggle          # Do Not Disturb
digit msg night on            # Night Light
digit msg volume 40           # set the volume
digit msg brightness up
digit msg lock
digit wallpaper ~/Pictures/beach.jpg
digit msg help                # everything else
```

Settings is stored in `~/.config/digit/config.toml`. You can edit it by hand, but
Settings is the easier way.

## Security

Digit never runs as root: privileged work goes through PackageKit or polkit, and the lock
screen checks your password in a separate process. More in
[docs/security.md](docs/security.md).

## License

[MIT](LICENSE). Fonts and crates keep their own licenses.
Lyrics come from [lrc.red](https://lrc.red).
