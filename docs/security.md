# Digit: security model

Digit runs as you, never as root. Whenever something needs more rights, a system
service or polkit asks for your password, and Digit itself never sees it. The one
exception is the lock screen, which has to check your password; it does that in a
separate process (see below).

## Settings

`digit-settings` changes the system, so it follows these rules without exception.

1. **Never root.** The app always runs as the logged-in user. It has no setuid bit, no `sudo`/`pkexec` wrapper and no helper daemon of its own.
2. **Privileged work goes through audited system services.** Packages are installed, removed and updated by PackageKit; firmware is read from fwupd. Both are D-Bus services that ask polkit for every privileged action, so authentication happens in the session's polkit agent and the app never sees a password.
3. **Trusted packages only.** Installs and driver switches set PackageKit's `only-trusted` flag: unsigned packages or untrusted repositories fail instead of installing.
4. **Preview before change.** Every removal, update and driver switch runs as a simulation first and shows the complete list of affected packages. Nothing changes until that list is confirmed.
5. **Protected core.** Removal is refused when the app or anything it would take with it belongs to the protected set (kernel, glibc, systemd, polkit, PackageKit, zypper/rpm, Mesa, NVIDIA driver packages, PipeWire, niri and others; see `crates/kit/src/guard.rs`). Removals that would pull in more than 40 packages are stopped too.
6. **No shells, no string commands.** External programs (`flatpak`, `digit`, a terminal) are started from argument lists. Flatpak application ids and PackageKit package ids are validated before use, and package ids are only ever ones PackageKit itself returned.
7. **One operation at a time.** A global lock prevents overlapping package transactions from the app.
8. **Rolling releases stay visible.** On Tumbleweed, Slowroll and MicroOS, system upgrades need `zypper dup`, which can ask about conflicts and vendor changes. The app opens it in a terminal so every question is seen and answered; the password goes to `sudo` there, never to the app.
9. **Desktop settings are plain files.** Digit's own options live in `~/.config/digit/config.toml`, written atomically (temporary file and rename).
10. **App theming is opt-in.** `theme_gtk` and `theme_qt` default to false. Digit does not change GTK/Qt configuration, desktop gsettings or toolkit session environment unless requested in Settings. The shell is the only toolkit theme writer; it snapshots original files and explicit gsettings values under `$XDG_STATE_HOME/digit/app-themes` (default `~/.local/state/digit/app-themes`) before enabling a toolkit, and restores them when disabled. Icon and window-button choices apply only on explicit changes in Settings.

### Optional device support

Settings and the shell request explicit consent before invoking the root-owned
`/usr/lib/digit/device-support` through `pkexec`. This one-shot executable ships
with Digit, has no setuid bit and uses the default polkit authorization.
Settings can enable or disable a compiled-in model key. On package removal,
the helper also accepts `cleanup` without arguments. This only removes regular
files whose paths and contents match the built-in rules.
It never executes a shell or reads rule content from the user's installation.
It checks the connected USB ID before enabling, refuses to overwrite custom
rules and removes only matching rule files. The rule grants active local
sessions raw HID access for that USB model. It applies to other applications
in those sessions too. Reconnect the receiver after disabling.


## Store

- **Flatpak** runs from an argument list. Flathub is added for your user, so its apps
  install without a password; a system-wide remote asks polkit.
- **Other distros:** system packages go through PackageKit with `only-trusted`, like Settings.
- **Arch:** packages are installed, removed and updated with `pkexec pacman`, so polkit
  asks for the password. pacman checks repository signatures as configured in
  `pacman.conf`. Package names starting with `-` are refused, and so is removing a
  package from the protected core above.
- **Local package files** (`.pkg.tar.*`, `.deb`, `.rpm`) opened in Store show what they
  are before installing. They are unsigned as a rule, so they install without the
  trusted-only check: `.deb` and `.rpm` through PackageKit, Arch packages with
  `pacman -U` (which accepts unsigned files by default). Only install files you trust.
- **AppImages** run as your user, like any program you download.

## Lock screen

- `digit lock` runs in a separate process named `digit-lock`. It owns the
  [Wayland session lock](https://wayland.app/protocols/ext-session-lock-v1)
  and can run without the shell. Restarting the shell leaves the locker running.
  The shell reconnects to a per-display status socket with no unlock command.
- Only the compositor's lock confirmation counts as locked. If session locking
  is unavailable, Digit reports failure. A preview never secures the session.
- The locker passes your password to a short-lived PAM helper (`digit auth`)
  through a pipe. Both wipe their password buffers. The helper disables core
  dumps and has a 30-second deadline. Digit looks for the `digit`, `swaylock`
  and `login` PAM service files in that order. No external locker is launched.
- With **Unlock GNOME Keyring** on, which is the default, the same helper then hands a
  password that was right to your own `gnome-keyring-daemon`, over its control
  socket and as GNOME's PAM module does, so the login keyring opens too. The
  socket and the process behind it must be yours. The password is in no argument,
  environment variable or log, and a preview never sends it. A keyring that
  refuses it or doesn't answer in 2 seconds stays closed, and the screen unlocks
  all the same.
- **Lock at login**, off by default, locks as the shell first starts in a session,
  before it draws anything. It is weaker than a login screen: see
  [Lock at login](#lock-at-login).
- With lock on sleep enabled, Digit cancels its own suspend request if the
  compositor hasn't confirmed the lock. For sleep requested elsewhere, the
  shell uses a [logind delay inhibitor](https://systemd.io/INHIBITOR_LOCKS/).
  The system can still suspend when the delay expires. The shell retries on
  resume if confirmation was missing.

### Lock at login

**This doesn't replace a display manager that asks for your password.** With automatic
login the session is already open, and Digit locks it from the inside. That keeps a
passer-by out. To protect the computer from someone with time alone with it, turn automatic
login off, and encrypt the disk.

- **There is a gap before the lock.** The compositor runs first, with its shortcuts and
  whatever it starts itself, until it confirms the lock. That is usually under a second, but up
  to about 15 while a lock fails and is tried again. Someone at the keyboard, or a USB device
  that types, can use it to open a program.
- **The shell has to start.** If Digit can't start, or crashes three times within a minute,
  nothing locks the session. The same goes for a compositor that starts without Digit.
- **The setting has to be readable.** If neither `config.toml` nor its last valid copy can be
  read, Digit uses its defaults, where this is off.
- **If the lock isn't confirmed** after three tries, Digit asks logind how the session was
  opened. After a login known to ask who you are (SDDM, GDM or LightDM without automatic login)
  the desktop opens and says that the lock failed. Any other session ends, including greetd's,
  which doesn't tell the two apart. Only if neither the compositor nor logind can end it does
  the desktop open unlocked, and it says so.
- **A crash doesn't skip it.** The session counts as locked only once the compositor confirmed
  it. A shell that crashes before that locks when it starts again.
- **Unlock GNOME Keyring** checks that your user runs the daemon, not which program it is. A
  malicious program already running as you could take its place and receive the password. Locking
  the screen later doesn't lock the keyring again.

### If the lock screen fails

A crashed locker can leave the session locked. Recovery depends on the
compositor. See [Frozen lock screen](troubleshooting.md#frozen-lock-screen)
for console access and recovery options.

## Polkit agent

Digit registers its own polkit authentication agent for the login session (`crates/shell/src/polkit.rs`).

- Only polkitd may start or cancel a request: the D-Bus sender is checked against the owner of `org.freedesktop.PolicyKit1`.
- The dialog takes the keyboard exclusively (layer-shell exclusive mode), so no other client receives what is typed, and it shows which process asked and for which action.
- The password is handed to polkit's own helper (`/run/polkit/agent-helper.socket`, or the setuid helper as a fallback) and never to polkitd or any other process by Digit. It is never written to disk or logs, and its buffer is overwritten right after it is sent.
- Three failed attempts end the request. Escape or Cancel dismisses it, and nothing runs.
- Set `polkit = false` in `config.toml` to leave authentication to another agent.

## Network

Digit has no account, no telemetry and no server of its own. This is what it sends, and
when. Whoever is asked also sees your IP address, as with any web request.

| What | Where | When | Off with |
|---|---|---|---|
| Title and artist of the song that plays | `lrc.red` | The Lyrics widget is on (it's off by default) and has no answer kept, nor the Sonora player, when it plays, a time for each word | **Look up online** in the widget's options, or the widget itself |
| Your city's name, then its coordinates | `open-meteo.com` | A city is set for the weather | Leaving the city empty |
| A request for the calendar, with the user name and password if you gave them | The addresses you subscribed to | Calendars are added, when you open the notch or the calendar, at most every 15 minutes (sooner after a failure) | Removing them in **Settings > Calendars** |
| A request for the cover | The address the player gives for it | A player shows art from the web | Hiding that player |
| A request for the picture | The address it was dragged from | You drop a picture from a browser on the tray | |
| Searches and requests for apps and updates | Your distribution's repositories, Flathub, the AUR, and GitHub or the address in an AppImage for its updates | You use Store or look for updates in Settings | |
| This computer's name, and the files you chose | Devices on your network, over LocalSend or KDE Connect | You open the share panel, and send | |

A calendar's password is kept in `~/.local/share/digit/calendars.toml`, which only your user
can read. It isn't encrypted: other programs you run can read it, and so can anyone who can
read the disk, unless that is encrypted. Give Digit a user that can only read the calendar, or
an app password, where the server has them. `config.toml` has the address and the user name.
Some addresses are a secret by themselves, such as Google's private ones, so be careful with
who gets that file too. `curl` is told the address and password over a pipe, not in its
arguments, and doesn't take the password to another server when it's sent on, or from `https`
to `http`. An `http` address sends the password readable to anyone on the way; Settings says
so when you type one.

Lyrics are asked for by name, so only what is a song by one of these is asked for, in any player:

- It's a sound file on this computer (mp3, flac, ogg…). No other file ever is.
- It names an album.
- It's on a site for music (YouTube Music, Spotify, SoundCloud, Apple Music, Deezer, TIDAL,
  Bandcamp, Qobuz, Amazon Music). Chromium-based browsers don't tell the site.
- Its title says so ("Official Music Video", "Lyrics"), or its channel is a VEVO or "- Topic" one.

And what's asked for is kept narrow:

- Nothing longer than 10 minutes, and nothing whose length isn't known, but for sites for
  music in browsers that don't tell it. No Shorts on YouTube, where the browser tells the page.
- An answer is kept in `~/.cache/digit/lyrics`, so a song isn't asked for each time it
  plays. One without a time for each word is asked for again after
  14 days.
- Skipping through songs asks for 10 at most, and then for one every two seconds.
- Only addresses on `https://lrc.red/` are followed from its answers.
- Answers are read as text and never run. Requests use HTTPS only, with a limit on time and size.

## Files

- **Thumbnails** from other apps' thumbnailers run inside `bwrap`, with no network, a
  read-only `/usr` and `/etc`, a clean environment and access only to the one file
  being previewed. Without `bwrap` installed, those thumbnails are skipped.
- **"Show in folder"** requests from other apps (`org.freedesktop.FileManager1`) are
  answered only while Digit runs. The paths they send are opened as files, never run.

## Downloads in the dock

- No browser's own files are read, neither its history nor its list of downloads.
- Browsers with KDE's Plasma Integration extension report their downloads to Digit over the
  session's D-Bus, as `org.kde.JobViewServer`: name, folder, size and speed. The extension
  sends the address too, which Digit ignores. Only the program that reported a download can
  change or end it.
- For other browsers Digit looks at the names and sizes of unfinished files (`.crdownload`,
  `.part`) in your Downloads folder.
- When a download begins, Digit asks the compositor where the focused window and the pointer
  are, for the icon to fly from there.
- The Download Center in Files asks the shell for this list over its socket, which only your
  user can open. Pause, Resume and Cancel go only to the browser that reported the download.
- The last 100 downloads that ended are remembered with name, place, size and time, in memory
  only, until you log out or the shell restarts. **Clear** empties the list and deletes no files.
- Nothing is saved, logged or sent. Turning **Downloads** off under Dock in Settings stops all
  of it. Files then still lists unfinished files in the folder.
