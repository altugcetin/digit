# Installing Digit

[Check compatibility](compatibility.md) · [Troubleshoot installation and login](troubleshooting.md#missing-login-entry)

Digit runs on **Hyprland** or **niri**. There are four ways to install it:

| | Arch Linux (AUR) | Fedora (COPR) | openSUSE (COPR) | From source |
| --- | --- | --- | --- | --- |
| Distros | Arch and Arch-based | Fedora 44+ | Tumbleweed | Arch, Fedora 44+, openSUSE Tumbleweed |
| Goes to | `/usr` | `/usr` | `/usr` | `/usr/local` |
| Updates | your AUR helper | `sudo dnf upgrade` | `sudo zypper dup` | `git pull`, `make`, `sudo make install` |

Use one of them: `make install` stops when a package is installed.

## Arch Linux (AUR)

```bash
yay -S digit-git hyprland    # or niri
```

Any AUR helper works. The package builds the latest commit and installs everything
system-wide, the login sessions and the lock screen's PAM service included. Leave the
compositor out if you have one: the package doesn't pull one in. Optional features
(Wi-Fi, Bluetooth, screen recording, phones in Files…) are listed as optional
dependencies; pacman shows them after the install.

## Fedora (COPR)

```bash
sudo dnf copr enable elrondforwin/digit
sudo dnf install digit-git          # or: digit-git niri
```

The package is ready-built. If you have neither compositor, Hyprland comes with it, from the
[`lionheartp/Hyprland`](https://copr.fedorainfracloud.org/coprs/lionheartp/Hyprland/) COPR
that the first command enables too. A compositor you already have is kept, and nothing
is added next to it.

## openSUSE Tumbleweed (COPR)

```bash
sudo zypper addrepo --refresh https://copr.fedorainfracloud.org/coprs/elrondforwin/digit-opensuse/repo/opensuse-tumbleweed/elrondforwin-digit-opensuse-opensuse-tumbleweed.repo
sudo zypper install digit-git       # or: digit-git niri
```

This is the same package, built for Tumbleweed. Zypper asks once whether to trust the
repository's key: answer `a` (always), as Enter rejects it and stops the install. Hyprland
comes from openSUSE itself, when you have neither compositor.

## From source

The packages to install first are in the [README](../README.md#building-from-source), one
command for each distro. Digit needs Rust 1.97+, GTK 4.18+ and gtk4-layer-shell 1.2+. If
your distro's Rust is older, get it from [rustup](https://rustup.rs).

```bash
git clone https://github.com/altugcetin/digit.git
cd digit
make                 # builds Digit and downloads its fonts, as your user
sudo make install
```

`make` downloads fixed versions of Readex Pro, Rubik and Material Symbols and checks them
against `packaging/fonts.txt`. `make install` then puts in place:

| What | Where |
| --- | --- |
| Programs | `/usr/local/bin` |
| Launchers, icons and fonts | `/usr/local/share` |
| Login sessions | `/usr/share/wayland-sessions` |
| Helper for [USB headsets](#optional-usb-headset-battery-support) | `/usr/lib/digit` |
| The lock screen's PAM service | `/etc/pam.d/digit`, unless there is one |

Before replacing files, `make install` checks the inputs and stages each file on
its destination filesystem. If a replacement fails or the installer receives
INT, TERM or HUP, it attempts to restore the previous files. A power loss or
SIGKILL can still interrupt this step. In that case, rerun `make install`
from the same complete build before logging back in.

The first two move with `PREFIX`, given to install and uninstall alike:
`sudo make install PREFIX=/opt/digit`. Fonts and launchers are only found there when the
system looks in that folder's `share`.

### Automatic login

A login manager that logs you in by itself opens the desktop without a password, and leaves
the keyring your apps keep theirs in locked. **Settings → Lock and power → Lock at login**
makes Digit's lock screen ask for it instead, once per session, and **Unlock GNOME Keyring**
opens that keyring with the same password. It must be the keyring's own password too, as it is
unless you changed one of them alone. KWallet isn't opened.

**Lock at login** is off by default, and it doesn't replace a login manager that asks for your
password: the session is already open when the lock comes. It locks after every login, also one
that asked for your password. If the lock can't come after an automatic login, the session ends.
Where every session logs in by itself again, or with greetd, a lock that keeps failing keeps
ending it: log in on a console and set `lock_at_login = false` in
`~/.config/digit/config.toml`. See the
[security model](security.md#lock-at-login).

### Optional packages

| For | Arch | Fedora | openSUSE |
| --- | --- | --- | --- |
| Terminal for Super+Return, when you have none | `kitty` | `kitty` | `kitty` |
| Screenshots that stay on the clipboard | `wl-clipboard` | `wl-clipboard` | `wl-clipboard` |
| Screen recording | `gpu-screen-recorder` | `gpu-screen-recorder` (in the Hyprland COPR) | `gpu-screen-recorder` |
| X11 apps on niri | `xwayland-satellite` | `xwayland-satellite` | `xwayland-satellite` |
| Creating and extracting ZIP files | `zip unzip` | `zip unzip` | `zip unzip` |
| 7-Zip extraction in Files | `7zip bubblewrap` | `7zip bubblewrap` | `7zip bubblewrap` |
| Audio visualizer | `cava` | `cava` | `cava` |
| Apps from Flathub | `flatpak` | `flatpak` | `flatpak` |
| System apps in Store | `archlinux-appstream-data` | `PackageKit` | `PackageKit PackageKit-backend-zypp` |
| Wi-Fi and connections | `networkmanager` | `NetworkManager` | `NetworkManager` |
| Bluetooth | `bluez` | `bluez` | `bluez` |
| System updates and drivers in Settings | `packagekit` | `PackageKit` | `PackageKit PackageKit-backend-zypp` |
| Firmware in Settings | `fwupd` | `fwupd` | `fwupd` |
| AppImages | `squashfs-tools fuse2` | `squashfs-tools fuse-libs` | `squashfs libfuse2` |
| Phones over USB in Files | `gvfs-mtp` | `gvfs-mtp` | `gvfs-backends` |
| GTK 3 apps in the Digit look | `adw-gtk-theme` | `adw-gtk3-theme` | not packaged |
| Qt apps in the Digit look | `breeze qt6ct` | `plasma-breeze-qt6 plasma-breeze-common qt6ct` | `breeze6-style qt6ct` |

On Arch, run `sudo pacman -Fy` once so Store can tell apps from libraries.

### Coming from install.sh

The old `install.sh` put Digit in `~/.local`, where it hides a newer one. Log out of the
Digit session, then remove that copy from a checkout before you install again or switch to
the package:

```bash
sudo make uninstall PREFIX="$HOME/.local"
```

## First login

Log out, pick **Hyprland with Digit** or **niri with Digit** on the login screen and
log in. A welcome screen walks you through the basics.

A session is listed only when its compositor is installed. Add the other compositor later
and its session shows up by itself.

Digit keeps its compositor config in `~/.config/digit/hyprland` or
`~/.config/digit/niri`. Your usual `~/.config/hypr` and `~/.config/niri` are never
touched, and your normal Hyprland or niri session keeps working as before. Your own
lines go in `user.lua` or `user.kdl` in that folder: they load last and Digit never
overwrites them.

If you start Digit inside a regular Hyprland or niri session, Settings shows a
yellow exclamation mark beside the window buttons. Hover over it for details.
Shell settings such as wallpaper and dock appearance take effect immediately.
Digit saves compositor settings, including shortcuts, window rules and display
layouts, for your next login to the corresponding Digit session. Your current
compositor keeps its own settings.

## Uninstalling

**AUR:** `sudo pacman -R digit-git`

**Fedora:** `sudo dnf remove digit-git`

**openSUSE:** `sudo zypper remove digit-git`

**From source:** run `sudo make uninstall` in your checkout, with the same `PREFIX` if you
gave one. It leaves alone anything that belongs to a package.

Uninstalling removes unchanged Digit USB receiver rules from
`/etc/udev/rules.d`. Custom rules and symlinks stay in place. Reconnect the
receiver to drop any remaining access. Upgrading keeps the rules.

Either way your settings in `~/.config/digit` stay. Remove them by hand if you want a clean
slate.

`digit-settings --prepare-session hyprland` (or `niri`) writes the session config
without a display, for headless setups. `digit-settings --nvidia-env on` adds NVIDIA's
variables to it, as the switch in Settings does.

## Optional download progress

The dock shows how much of a download has arrived in any browser. For the percentage and the
time left, install `plasma-browser-integration` and the browser's
[Plasma Integration](https://community.kde.org/Plasma/Browser_Integration) extension. It
doesn't need Plasma to run.

## Optional RGB lighting

RGB lighting is off until you turn it on. Install the native `openrgb` package
(tested with OpenRGB 1.1), open **Settings → System → Accessories** and turn on
**RGB lighting**. Until then Digit never runs OpenRGB. Digit runs the CLI as your
user. If a device is missing, check whether `openrgb --list-detailed` sees it
with your normal account, then select **Refresh**. On older versions, use
`openrgb --list-devices`. Digit hides profile controls when OpenRGB lacks
`--list-profiles`.

Without a server, every OpenRGB call scans the hardware first, which can take
seconds. While RGB lighting is on, Digit keeps a local server running
(`openrgb --server --server-host 127.0.0.1`) so changes reach the lights at once.
Digit starts it as its own user service, `digit-openrgb.service`, not as a child
of the shell, and starts it again when you log in. Turning RGB
lighting off stops only that service. A server you started yourself is used
as it is and left running.

Choose a device or **All devices**, select an effect and press **Apply**.
Shared effects, brightness and speed depend on hardware support. **Match desktop
accent** follows subsequent accent changes. **Apply on login** restores the
last applied settings or loaded profile when the shell starts. Both are opt-in.
Saving a profile captures the state OpenRGB can read, which can vary by device.

## Optional USB headset battery support

Digit reads device batteries from UPower and connected Bluetooth devices from BlueZ.
Digit also supports direct battery queries for these Razer USB receivers.

| Headset | USB ID | Status |
| --- | --- | --- |
| Barracuda X Chroma | `1532:0574` | Tested on hardware |
| Barracuda X (2022), Macronix | `1532:0552` | Experimental |
| Barracuda X (2022), YS-Tech | `1532:0550` | Experimental |

The 2022 readers query battery percentage and USB cable presence. The
charging indicator on these models means a cable is connected, including
when the battery is full. Digit leaves devices with a dedicated kernel
driver to UPower. Each USB ID has its own access rule and preferences.

Protocol references include the [Linux Barracuda X observations](https://github.com/leag/razer-barracuda/blob/main/docs/PROTOCOL.md#battery-and-cable-queries)
and [USB bridge framing](https://github.com/mehdibouchami/razer-barracuda-x-battery/blob/main/src/Protocol.cs).

Connect the receiver while Digit is running and choose **Yes**, or open
**Settings → System → Accessories → Headset batteries** and choose **Enable**.
If the receiver is already connected when Digit starts, the first prompt
appears after five seconds. Approve the change through polkit. **No** skips
this connection and future startups. Reconnecting the USB receiver while
Digit is running offers support again. **Never ask
again for this device** saves a per-user preference and keeps the manual option
available. Receivers with no usable serial share this preference by model.

The optional rule gives applications in the active local session raw read and
write access to receivers of that model. **Disable** in Accessories stops Digit’s
USB battery checks and prompts for this model until you choose **Enable**.
If Digit installed an access rule, disabling also removes it through polkit.
Reconnect the receiver to drop any remaining USB access from that rule.
Other system rules and standard UPower and Bluetooth readings are unaffected.

### Adding a device

Check UPower and BlueZ first. Each source in `crates/shell/src/devices.rs`
publishes its complete list independently. An empty list clears that source.
The shell combines the lists for battery history, notifications and widgets.

For a USB receiver with a verified battery protocol, add its vendor and product
IDs and rule to `crates/kit/src/receivers.rs`, the label to `device_support.rs`
and the reader to `crates/shell/src/devices/hid.rs`. Check the interface too if the
receiver exposes multiple HID nodes. Keep requests bounded, return no reading
when disconnected, and test against the exact hardware before enabling a model.
Ship a narrowly scoped optional rule if needed. Run the Barracuda hardware test
with `cargo test -p digit-shell live_barracuda -- --ignored --nocapture`.
