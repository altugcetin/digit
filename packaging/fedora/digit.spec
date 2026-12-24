# Build with packaging/fedora/srpm.sh, which makes the two tarballs and fetches the fonts (packaging/fonts.txt).
# Line numbers are enough debug information; with all of it, compiling digit takes over 7 GB.
%global rustflags_debuginfo 1
# Cargo's own number for a release build, so more than one core works on digit.
%global rustflags_codegen_units 16
# openSUSE has no flags of its own for Rust.
%{!?build_rustflags:%global build_rustflags -Cdebuginfo=1 -Cstrip=none -Cforce-frame-pointers=yes}

# srpm.sh puts "snapshot" above this for digit-git, a build of any commit: its date and hash.
%global base 0.1.0

Name:           digit%{?snapshot:-git}
Version:        %{base}%{?snapshot:^%{snapshot}}
Release:        1%{?dist}
Summary:        A calm GTK4 desktop for Hyprland and niri

# Digit is MIT. The rest: the crates built into it, niri's icon (GPL) and the fonts (OFL, Apache).
License:        MIT AND Apache-2.0 AND Apache-2.0 WITH LLVM-exception AND ISC AND Unicode-3.0 AND (Apache-2.0 OR MIT) AND (Unlicense OR MIT) AND (Apache-2.0 WITH LLVM-exception OR Apache-2.0 OR MIT) AND (BSD-2-Clause OR Apache-2.0 OR MIT) AND GPL-3.0-or-later AND OFL-1.1
URL:            https://github.com/altugcetin/digit
Source0:        digit-%{base}.tar.gz
# The crates in Cargo.lock, so the build needs no network.
Source1:        digit-%{base}-vendor.tar.zst
# Fedora has no Readex Pro or Material Symbols, and its Rubik is from 2020.
Source10:       ReadexPro.ttf
Source11:       OFL-ReadexPro.txt
Source12:       Rubik.ttf
Source13:       OFL-Rubik.txt
Source14:       MaterialSymbolsRounded.ttf
Source15:       MaterialSymbolsOutlined.ttf
Source16:       MaterialSymbolsSharp.ttf
Source17:       LICENSE-MaterialSymbols.txt

ExclusiveArch:  x86_64

BuildRequires:  cargo >= 1.97
BuildRequires:  rust >= 1.97
BuildRequires:  gcc
BuildRequires:  make
BuildRequires:  zstd
BuildRequires:  desktop-file-utils
BuildRequires:  pkgconfig(gtk4) >= 4.18
BuildRequires:  pkgconfig(gtk4-layer-shell-0) >= 1.2
BuildRequires:  pkgconfig(wayland-client)

# One of the two at a time; `dnf swap digit-git digit` changes over.
%if 0%{?snapshot:1}
Provides:       digit = %{version}-%{release}
Conflicts:      digit
%else
Conflicts:      digit-git
%endif

Requires:       hicolor-icon-theme
%if 0%{?suse_version}
Requires:       pam%{?_isa}
%else
Requires:       pam-libs%{?_isa}
%endif
Requires:       gvfs
Requires:       polkit
Requires:       upower
Requires:       playerctl
Requires:       wtype
Requires:       curl
Requires:       slurp
Requires:       xdg-desktop-portal-gtk

# A compositor: whichever is there already, and Hyprland when there is none. openSUSE has it,
# Fedora doesn't: without the lionheartp/Hyprland COPR, niri comes instead.
Recommends:     (hyprland or niri)
Suggests:       hyprland
Recommends:     (xdg-desktop-portal-gnome if niri)
Recommends:     (xwayland-satellite if niri)
Recommends:     (xdg-desktop-portal-hyprland if hyprland)
%if 0%{?suse_version}
# For X11 apps; Hyprland's package doesn't bring it here.
Recommends:     (xwayland if hyprland)
%endif

Recommends:     NetworkManager
Recommends:     bluez
Recommends:     pipewire-pulseaudio
Recommends:     wireplumber
Recommends:     PackageKit
Recommends:     flatpak
Recommends:     bubblewrap
Recommends:     7zip
Recommends:     wl-clipboard
Recommends:     kitty
Recommends:     cava
# Not in Fedora; comes along when an enabled repository has it.
Recommends:     gpu-screen-recorder
Recommends:     qt6ct
%if 0%{?suse_version}
Recommends:     power-profiles-daemon
Recommends:     PackageKit-backend-zypp
Recommends:     squashfs
Recommends:     libfuse2
Recommends:     gvfs-backends
Recommends:     breeze6-style
%else
Recommends:     ppd-service
Recommends:     squashfs-tools
Recommends:     fuse-libs
Recommends:     gvfs-mtp
Recommends:     adw-gtk3-theme
Recommends:     plasma-breeze-qt6
Recommends:     plasma-breeze-common
%endif

Suggests:       fwupd
Suggests:       tesseract
Suggests:       scrcpy
Suggests:       android-tools
Suggests:       libjxl-utils
Suggests:       gvfs-afc
Suggests:       kde-connect
Suggests:       gstreamer1-plugins-good
Suggests:       gstreamer1-plugin-libav
Suggests:       openrgb

%description
Digit is a desktop for the Hyprland and niri compositors: a notch, a dock,
Spotlight, Control Center, notifications and a lock screen, with its own
Settings, Files, Store and Screenshot apps. It adds "Hyprland with Digit" and
"niri with Digit" to the login screen and leaves your own compositor config
alone.

%prep
%autosetup -n digit-%{base} -a 1
mkdir -p .cargo
cat > .cargo/config.toml <<'EOF'
[source.crates-io]
replace-with = "vendored-sources"
[source.vendored-sources]
directory = "vendor"
EOF

%build
export RUSTFLAGS='%{build_rustflags}'
make build CARGO_FLAGS='--frozen -j%{_smp_build_ncpus}'

%install
%make_install PREFIX=%{_prefix} FONTS=%{_sourcedir}

%check
desktop-file-validate %{buildroot}%{_datadir}/applications/*.desktop

%files
%license LICENSE
%license %{_datadir}/fonts/digit/*.txt
%doc README.md
%{_bindir}/digit
%{_bindir}/digitctl
%{_bindir}/digit-files
%{_bindir}/digit-session
%{_bindir}/digit-settings
%{_bindir}/digit-snap
%{_bindir}/digit-store
%{_prefix}/lib/digit/
%{_datadir}/applications/dev.digit.*.desktop
%{_datadir}/fonts/digit/
%{_datadir}/icons/hicolor/scalable/apps/dev.digit.*.svg
%{_datadir}/wayland-sessions/digit-*.desktop
%config(noreplace) %{_sysconfdir}/pam.d/digit
