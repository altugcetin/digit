# Builds Digit and puts it in place: `make`, then `sudo make install`.
# Packages install with PREFIX=/usr and DESTDIR, so this is the one list of what goes where.

PREFIX ?= /usr/local
CARGO ?= cargo
CARGO_FLAGS ?= --locked
INSTALL ?= install
# Where the fonts are downloaded to and installed from; empty leaves them out.
FONTS ?= target/fonts

BINS := digit digitctl digit-settings digit-store digit-files digit-snap
FONT_FILES := $(shell cut -d' ' -f2 packaging/fonts.txt)
BIN = $(DESTDIR)$(PREFIX)/bin
SHARE = $(DESTDIR)$(PREFIX)/share
SESSIONS = $(DESTDIR)/usr/share/wayland-sessions
# Commands in /usr/bin are found by name; anywhere else, launchers and login screens get the path.
FROM = $(if $(filter /usr,$(PREFIX)),,$(PREFIX)/bin/)
# A package's own files are left to the package.
PACKAGED = [ -z "$(DESTDIR)" ] && [ "$(PREFIX)" != /usr ] && [ -e /usr/bin/digit ]

all: build fonts

build:
	$(CARGO) build --release $(CARGO_FLAGS) -p digit-shell -p digitctl -p digit-settings -p digit-store -p digit-files -p digit-snap

fonts:
	@mkdir -p "$(FONTS)"
	@while read -r sum name url; do \
		echo "$$sum  $(FONTS)/$$name" | sha256sum --check --status 2>/dev/null && continue; \
		echo "Downloading $$name"; \
		curl -fsSL --proto '=https' -o "$(FONTS)/$$name.part" "$$url" || exit 1; \
		echo "$$sum  $(FONTS)/$$name.part" | sha256sum --check --quiet || exit 1; \
		mv -f "$(FONTS)/$$name.part" "$(FONTS)/$$name"; \
	done <packaging/fonts.txt

install:
	@[ -x target/release/digit ] || { echo "Nothing is built yet: run make first, without sudo."; exit 1; }
	@if $(PACKAGED); then echo "Digit is installed from a package. Remove that first."; exit 1; fi
	@for f in $(if $(FONTS),$(FONT_FILES)); do [ -e "$(FONTS)/$$f" ] || { echo "The fonts are missing: run make fonts first, without sudo."; exit 1; }; done
	@case "$(PREFIX)" in *[!A-Za-z0-9_./+-]*) echo "Login screens can't start a session from $(PREFIX); use a folder without spaces or quotes."; exit 1; esac
	for b in $(BINS); do $(INSTALL) -Dm755 target/release/$$b "$(BIN)/$$b" || exit 1; done
	$(INSTALL) -Dm755 data/session/digit-session "$(BIN)/digit-session"
	for f in data/applications/*.desktop; do t="$(SHARE)/applications/$${f##*/}"; $(INSTALL) -Dm644 $$f "$$t" && sed -i 's|^Exec=digit-|Exec=$(FROM)digit-|' "$$t" || exit 1; done
	for f in data/icons/hicolor/scalable/apps/*.svg; do $(INSTALL) -Dm644 $$f "$(SHARE)/icons/hicolor/scalable/apps/$${f##*/}" || exit 1; done
	for f in $(if $(FONTS),$(FONT_FILES)); do $(INSTALL) -Dm644 "$(FONTS)/$$f" "$(SHARE)/fonts/digit/$$f" || exit 1; done
	@# The rest has one place, whatever the prefix.
	for f in data/session/*.desktop; do t="$(SESSIONS)/$${f##*/}"; $(INSTALL) -Dm644 $$f "$$t" && sed -i 's|^Exec=digit-|Exec=$(FROM)digit-|' "$$t" || exit 1; done
	$(INSTALL) -Dm755 target/release/digit-device-support "$(DESTDIR)/usr/lib/digit/device-support"
	if [ -n "$(DESTDIR)" ] || [ ! -e /etc/pam.d/digit ]; then $(INSTALL) -Dm644 data/pam/digit "$(DESTDIR)/etc/pam.d/digit"; fi
	@[ -n "$(DESTDIR)" ] || $(MAKE) --no-print-directory caches

uninstall:
	for b in $(BINS) digit-session; do rm -f "$(BIN)/$$b"; done
	for f in Settings Store Files Snap; do rm -f "$(SHARE)/applications/dev.digit.$$f.desktop" "$(SHARE)/icons/hicolor/scalable/apps/dev.digit.$$f.svg"; done
	for f in $(FONT_FILES) 'ReadexPro[HEXP,wght].ttf' 'Rubik[wght].ttf'; do rm -f "$(SHARE)/fonts/digit/$$f"; done
	if [ -d "$(SHARE)/fonts/digit" ]; then rmdir --ignore-fail-on-non-empty "$(SHARE)/fonts/digit"; fi
	@if $(PACKAGED); then echo "The login sessions stay: they belong to Digit's package."; else $(MAKE) --no-print-directory uninstall-system; fi
	@[ -n "$(DESTDIR)" ] || $(MAKE) --no-print-directory caches

uninstall-system:
	rm -f "$(SESSIONS)/digit-hyprland.desktop" "$(SESSIONS)/digit-niri.desktop" "$(DESTDIR)/usr/lib/digit/device-support"
	if [ -d "$(DESTDIR)/usr/lib/digit" ]; then rmdir --ignore-fail-on-non-empty "$(DESTDIR)/usr/lib/digit"; fi
	if cmp -s data/pam/digit "$(DESTDIR)/etc/pam.d/digit"; then rm -f "$(DESTDIR)/etc/pam.d/digit"; fi
	for f in data/udev/*.rules; do t="$(DESTDIR)/etc/udev/rules.d/$${f##*/}"; if cmp -s $$f "$$t"; then rm -f "$$t"; fi; done

caches:
	@if command -v fc-cache >/dev/null; then fc-cache "$(SHARE)/fonts" || :; fi
	@if command -v update-desktop-database >/dev/null; then update-desktop-database -q "$(SHARE)/applications" || :; fi
	@if [ -e "$(SHARE)/icons/hicolor/icon-theme.cache" ] && command -v gtk4-update-icon-cache >/dev/null; then gtk4-update-icon-cache -qtf "$(SHARE)/icons/hicolor" || :; fi

.PHONY: all build fonts install uninstall uninstall-system caches
