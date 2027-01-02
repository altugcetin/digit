# Digit compatibility

Digit provides Wayland sessions for Hyprland and niri. Choose a distribution
below, then check the features that matter to you. The tables describe the
repository's packaging and implementation. A listed combination may still
need testing on your hardware.

## Distributions

| Target | Installation | Compositor selection |
| --- | --- | --- |
| [Arch Linux and Arch-based systems](install.md#arch-linux-aur) | AUR `digit-git` | Install Hyprland or niri explicitly. |
| [Fedora 44+](install.md#fedora-copr) | COPR `digit-git` | For niri, request `digit-git niri` together. Check the Hyprland COPR if choosing Hyprland. |
| [openSUSE Tumbleweed](install.md#opensuse-tumbleweed-copr) | COPR `digit-git` | Hyprland and niri come from the distribution. |

RPM packages recommend a compositor and matching portal. If you disable weak
dependencies, check that both are installed. The Arch recipe targets x86-64.
Other distributions and architectures have no test coverage claimed here.

[Building from source](install.md#from-source) requires Rust 1.97+, GTK 4.18+,
gtk4-layer-shell 1.2+ and Wayland development libraries. Use one installation
method at a time. Check `digit --version` for the build revision when available.

## Sessions

Use the **Hyprland with Digit** or **niri with Digit** login entry to let
Settings manage compositor options. Your ordinary session remains available.
Digit ships Lua configuration for Hyprland and KDL for niri. A Hyprland build
that only reads the older configuration syntax cannot load Digit's Lua files.

| Feature | Hyprland | niri |
| --- | --- | --- |
| User overrides under `~/.config/digit/` | `hyprland/user.lua` | `niri/user.kdl` |
| Screen sharing backend | `xdg-desktop-portal-hyprland` | `xdg-desktop-portal-gnome` |
| X11 applications | XWayland | `xwayland-satellite` |
| Tiling controls | Layout selection and per-workspace layouts | Scrolling columns, widths and centering |
| Overview with live windows | Spread, Grid and Ribbon | The same from niri 26.12, with Spread from top to bottom, or niri's own overview |
| Window shortcuts in the overview | For the window under the pointer | The same, once Super, Alt or Ctrl is pressed |
| Hide the focused window from screen sharing | Menu action or assigned shortcut | Use a window rule |
| Exclude matching apps from screencasts | Window rule | Window rule |
| Open an app on a numbered workspace via a rule | Available | Unavailable |
| Minimize shortcut | Moves the window to a special workspace | Unavailable |
| Allow tearing via a window rule | Requires the compositor tearing option | Unavailable |

If you set `XDG_CONFIG_HOME`, use that directory instead of `~/.config`.
Digit regenerates the files under each compositor's `digit/` subdirectory.
Keep custom rules in the user files listed above.

Screen sharing exclusions depend on the capture path. Verify the receiving
end with harmless content before relying on them. Screenshots and recordings
can use different paths.

## Graphics and displays

- **AMD and Intel** — No vendor-specific setup step is required by Digit.
  Check that the compositor works with your driver before changing Digit settings.
- **NVIDIA** — Digit offers optional session variables for NVIDIA systems.
  They are off by default. See [graphics troubleshooting](troubleshooting.md#graphics-and-scaling)
  for how to undo a change.
- **Hybrid graphics** — Diagnostics list detected GPUs and kernel drivers.
  The list alone cannot identify which GPU renders each application.
- **Multiple monitors and fractional scaling** — Digit reads output geometry
  and scale from the compositor. When reporting a problem, include each
  monitor's scale, resolution and refresh rate, plus any rotation or mirroring.

## Feature dependencies

| Feature | What to check |
| --- | --- |
| Wi-Fi management | NetworkManager and a managed wireless adapter |
| Bluetooth controls | BlueZ and a powered controller |
| Volume and mixer | PulseAudio or PipeWire with PulseAudio compatibility. Basic controls can fall back to WirePlumber's `wpctl`. |
| Battery information | UPower. Some [USB headsets](install.md#optional-usb-headset-battery-support) need separate device support. |
| Screen recording and instant replay | `gpu-screen-recorder` and a working encoder. The system picker also needs a portal. |
| Media controls and visualizer | An MPRIS player for controls and `cava` for visualization |
| RGB lighting | [OpenRGB](install.md#optional-rgb-lighting) and device access |
| Flatpak apps in Store | Flatpak and a configured remote |
| Lock screen | `digit lock` requires Wayland session lock and PAM. It runs independently of the shell. |

See [optional packages by distribution](install.md#optional-packages) for package
names. `digit doctor` checks a subset of services and programs. A detected
program does not establish that a particular device or encoder works.

## Known reports

- [Horizontal line at 125% scale on a 1920×1080 laptop](https://github.com/altugcetin/digit/issues/6).
  The reporter saw no line at 100%, 150% or 200%. The cause and affected
  configurations are unconfirmed. If you see the same symptom, add your
  compositor, driver and display details to that issue.

For other problems, start with [troubleshooting](troubleshooting.md) or
[search existing issues](https://github.com/altugcetin/digit/issues).
