# Installing Digit

Digit runs on **Hyprland** or **niri**. There are two ways to install it:

| | Arch Linux (AUR) | From source |
| --- | --- | --- |
| Distros | Arch and Arch-based | Arch, Fedora, openSUSE Tumbleweed/Slowroll |
| Goes to | `/usr` | `~/.local` |
| Updates | your AUR helper | `git pull` and `./install.sh` again |

Use one of them, not both: the installer stops when the package is installed.

## Arch Linux (AUR)

```bash
yay -S digit-git
```

Any AUR helper works. The package builds the latest commit and installs everything
system-wide, the login sessions and the lock screen's PAM service included. Optional
features (Wi-Fi, Bluetooth, screen recording, phones in Files…) are listed as optional
dependencies; pacman shows them after the install.

A compositor isn't pulled in. Install `hyprland` or `niri` if you have neither.

Installed from source before? Run `./install.sh --uninstall` in that checkout first:
its login sessions are in the way of the package's.

## From source

```bash
git clone https://github.com/altugcetin/digit.git
cd digit
./install.sh
```

In a graphical session it first prepares a few things in the terminal (build tools,
Rust, fonts), then opens a graphical installer. Use `--tui` for the text installer
instead.

The installer:

1. detects your distribution (Arch and Arch-based systems such as CachyOS,
   EndeavourOS, Manjaro and Garuda, Fedora, openSUSE Tumbleweed and Slowroll),
2. asks which compositor to use, Hyprland or niri,
3. shows a summary and asks before installing the missing packages with your
   package manager,
4. builds Digit and installs it to `~/.local/bin`, with its launchers and icons in
   `~/.local/share`,
5. installs the fonts (Readex Pro, Rubik, Material Symbols Rounded) to
   `~/.local/share/fonts/digit` and sets up Flathub,
6. adds the login session and the lock screen's PAM service (`/etc/pam.d/digit`),
   which asks for your sudo password.

It needs Rust 1.97+ (rustup is used when your distro's Rust is older), GTK 4.18+ and
gtk4-layer-shell 1.2+. Everything is checked and installed for you.

To update, pull and run the installer again:

```bash
git pull
./install.sh
```

### Options

```text
./install.sh --tui            use the text installer
./install.sh --wm niri        pick the compositor (niri | hyprland)
./install.sh --nvidia-env     add NVIDIA's variables to Digit's compositor config
./install.sh --yes            take the defaults without asking
./install.sh --no-deps        skip system packages
./install.sh --dry-run        only show what would happen
./install.sh --check          report what is installed and missing; changes nothing
./install.sh --uninstall      remove Digit (your settings stay)
```

The full log of the last run is in `~/.cache/digit/install.log`.

## First login

Log out, pick **Hyprland with Digit** or **niri with Digit** on the login screen and
log in. A welcome screen walks you through the basics.

Digit keeps its compositor config in `~/.config/digit/hyprland` or
`~/.config/digit/niri`. Your usual `~/.config/hypr` and `~/.config/niri` are never
touched, and your normal Hyprland or niri session keeps working as before. Your own
lines go in `user.lua` or `user.kdl` in that folder: they load last and Digit never
overwrites them.

## Distro notes

- **Terminal:** `kitty` is installed when it's missing, so Super+Return always opens
  something. If you have another terminal, Digit still finds and uses it.
- **Portals:** Hyprland gets `xdg-desktop-portal-hyprland`, niri gets
  `xdg-desktop-portal-gnome`, and both get `xdg-desktop-portal-gtk`. They handle
  screen sharing and file pickers.
- **X11 apps:** niri gets `xwayland-satellite`, and openSUSE's Hyprland gets `xwayland`.
- **Fedora:** niri comes from Fedora itself. Hyprland isn't in Fedora, so the
  [`lionheartp/Hyprland`](https://copr.fedorainfracloud.org/coprs/lionheartp/Hyprland/)
  COPR is enabled for it (Fedora 44 and newer). For `gpu-screen-recorder`, when no
  enabled repository has it, the installer enables
  [`brycensranch/gpu-screen-recorder-git`](https://copr.fedorainfracloud.org/coprs/brycensranch/gpu-screen-recorder-git/),
  the COPR that [upstream links](https://git.dec05eba.com/gpu-screen-recorder/about/#unofficial-install-methods).
- **Missing packages:** when `gpu-screen-recorder` or `cava` isn't available, the
  installer warns and installs everything else. Get them later from Digit Store.
- **openSUSE:** `adw-gtk3` isn't in the official repositories, so GTK 3 apps keep their
  own theme unless you install it yourself.
- **Arch:** the installer downloads pacman's file lists (`pacman -Fy`), which Digit
  Store uses to tell apps from libraries.

## Uninstalling

**AUR:** `sudo pacman -R digit-git`

**From source:** run `./install.sh --uninstall` in your checkout. It removes the
programs, launchers, login sessions and the PAM service, and leaves alone anything
that belongs to a package.

Either way your settings in `~/.config/digit` and the fonts stay. Remove them by hand
if you want a clean slate.

## Installer internals

For scripts and the graphical installer.

The graphical installer runs `./install.sh --engine --yes --wm hyprland --method source`.
Engine mode never reads the terminal and prints `@@digit step <id> <title>`,
`@@digit warn <text>`, `@@digit fail <text>` and `@@digit done` on stdout alongside the
regular log. Its step ids are `system`, `compositor`, `packages`, `rust`, `build`,
`install`, `session` and `fonts`. Privileged commands use `sudo -A` when
`SUDO_ASKPASS` is set. `--method package` isn't available from the installer: engine
mode exits with 3, and text mode compiles instead.

`--check` prints a `key=value` report: distro, family and support, GPU, compositors,
Rust and GTK, missing packages, free disk space in your home and installed Digit
sessions. It needs no network or sudo. `packages=` lists the missing packages
(kitty, portals, `gpu-screen-recorder` and `cava` included), separated by spaces and
empty when nothing is missing. It checks the compositor given with `--wm`, otherwise
the running one, the first installed one, or Hyprland.

Package checks read the local pacman or RPM database, providers and Arch groups
included. When nothing is missing, no package command runs and no password is asked.

`digit-settings --prepare-session hyprland` (or `niri`) writes the session config
without a display, for headless setups.

The log is saved without colors in `$XDG_CACHE_HOME/digit/install.log`, with the
previous run in `install.log.1`.

## Optional RGB lighting

RGB lighting is off until you turn it on. Install the native `openrgb` package
(tested with OpenRGB 1.1), open **Settings → System → Accessories** and turn on
**RGB lighting**. Until then Digit never runs OpenRGB. Digit runs the CLI as your
user. If a device is missing, check whether `openrgb --list-detailed` sees it
with your normal account, then select **Refresh**.

Without a server, every OpenRGB call scans the hardware first, which can take
seconds. **OpenRGB server** keeps a local server running
(`openrgb --server --server-host 127.0.0.1`) so changes reach the lights at once.
Digit starts it as its own user service, `digit-openrgb.service`, not as a child
of the shell, and starts it again when you log in. Turning the option or RGB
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
