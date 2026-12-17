# Desktop accessibility setup

After installing the native application, open **Preferences → Accessibility**.
The section checks status when first opened and provides **Refresh status**, **Enable / repair desktop**,
**Run full setup** (Bash or Zsh), and **Remove desktop setup**. Results, including
partial failures and missing dependencies, appear in expandable, copyable details.
Setup/removal buttons apply immediately, independently of Preferences Save/Cancel.
Opening the section only checks status. No packages are installed by these buttons.

Status appears beside the setup it describes: **Desktop accessibility**, the
selected **Bash/Zsh startup file**, and **TUI launchers** each have an independent
result. “Configured” means the saved setup matches this installation. The desktop
check also connects to the advertised accessibility bus and verifies a D-Bus
response; a discovery service returning a stale socket fails this check. These checks do not
test individual app fields, confirm a logout/app restart happened, or establish
that an already-open terminal or agent loaded the integration. Shell profiles
are inspected as data, never executed; manual source lines outside Hyprcorrect's
managed block are not detected. Only the shell you choose needs to be configured.
**Undo desktop setup** is a removal action, not a health check.

Or run these commands as your normal desktop user:

```sh
hyprcorrect setup                  # desktop accessibility + Bash/TUI integration
hyprcorrect setup --shell zsh      # use Zsh instead
hyprcorrect desktop setup         # desktop only; also refreshes installed apps
hyprcorrect desktop repair        # alias for desktop setup
hyprcorrect desktop status        # check configuration, launchers and bus access
hyprcorrect desktop status --json # independent desktop, Bash, Zsh and TUI checks
hyprcorrect desktop uninstall     # undo only desktop setup
```

The Omarchy plugin's explicit `setup` entry point runs `hyprcorrect setup`.
Loading/enabling the plugin and starting the daemon do not change other apps'
launchers. Package installation does not write another user's configuration.
The AUR recipes require `at-spi2-core`, `gsettings-desktop-schemas`, and Python 3; source
and prebuilt installations check dependencies and report missing packages.
The setup command does not invoke a package manager or elevate privileges.

## Session settings

Setup enables `org.gnome.desktop.interface toolkit-accessibility` with GSettings.
It records the previous boolean value when changing it. It also writes:

- `$XDG_CONFIG_HOME/environment.d/90-hyprcorrect-accessibility.conf` for
  applications started by the systemd user manager.
- `$XDG_CONFIG_HOME/uwsm/env.d/90-hyprcorrect-accessibility` for UWSM sessions,
  including Omarchy's compositor and applications launched from it.

Both set `QT_LINUX_ACCESSIBILITY_ALWAYS_ON=1`, `GTK_A11Y=atspi`,
`ACCESSIBILITY_ENABLED=1`, and `NO_AT_BRIDGE=0`. They leave input-method settings
and the screen-reader preference alone. The usual XDG defaults apply when
variables are unset. Existing files at these reserved paths are backed up before
replacement; other environment files are not edited.

Log out and back in to inherit these settings throughout the session. Other
session managers may need their own environment import mechanism; environment.d
alone does not configure every possible compositor or login shell.

## Application launchers

Setup scans application and autostart entries using user-before-system XDG
precedence. It recognizes Chromium, Chrome, Brave, Edge and Vivaldi command names;
Slack, Discord, Signal, Obsidian, Typora, VS Code/VSCodium, Cursor and Element;
and `electron` / versioned Electron executables. These share the same renderer
flag insertion. This is launcher recognition, not a separate text-editing adapter
or a certification of every input inside those apps.

It also recognizes `omarchy-launch-webapp URL` and `omarchy launch webapp URL`.
The flag goes after the URL because that wrapper's first argument is the URL.
Common `env VAR=value` and `uwsm-app --` prefixes are preserved. It updates
supported desktop-action commands too, keeping quoting, URL/file field codes,
icons, names, profiles and other options. For recognized launchers using D-Bus
activation, it sets `DBusActivatable=false` so the flagged Exec command is used.

System files are never modified. Setup creates user overrides, or backs up and
updates existing user entries. Already-present accessibility flags remain owned
by the user and are not removed on uninstall. Explicit disable/limited-mode
options are reported and left untouched. Hidden user entries keep hiding the
underlying system application.

Fully quit and reopen affected applications through their desktop launchers.
Flags cannot reconfigure an already-running process. Direct executable calls,
custom keybindings which bypass desktop entries, shell-script launchers, Flatpak
wrappers, arbitrary AppImages, and symbolic-link catalogue entries are not
automatically rewritten. Symlink entries are counted as skipped. Desktop startup
flags cannot repair missing accessibility interfaces or toolkit bugs.

Rerun `hyprcorrect desktop setup` after installing or updating applications.
Generated system overrides refresh from the current package launcher, and are
removed when that source disappears or no longer needs the override. Existing
user overrides stay authoritative. Setup does not add a package-manager hook or
a background watcher. `desktop status` reports missing/stale configuration and
bus availability; it does not inspect drafts or assert that every app field works.

## Backups and removal

The private journal at `$XDG_STATE_HOME/hyprcorrect/desktop-setup/state.json`
holds original contents/modes and the exact installed contents/modes. Each operation
records its intent before changing the destination, so a rerun can recover from
an interrupted write. Setups are serialized with a nonblocking file lock.

Uninstall restores original user files, removes generated overrides/environment
files, and restores the prior toolkit preference if setup changed it.

Other tools edit launchers too: Omarchy migrations add `StartupWMClass` to web
apps, and `xdg-settings` rewrites a browser's local entry when it becomes the
default. A launcher edited after setup is never overwritten. While it still has
the accessibility flag, setup accepts it as it is, and uninstall removes only
the lines setup wrote and keeps the other edit. A generated override edited this
way becomes the user's own file: it stops following package updates and stays
after uninstall, without the flag. A flag inside a command someone else rewrote
is theirs and stays. An edited launcher that lost the flag, or an edited session
file, is reported and left untouched; add the flag back or delete the file, then
rerun setup. A deleted launcher is forgotten, and a deleted session file is
written again.

Do not delete the journal while you still want to undo managed changes. It can
contain private launcher arguments and is stored with mode 0600 inside an
owner-only directory.

`hyprcorrect input uninstall bash` (or `zsh`) separately removes shell integration.
Uninstalling the bar companion does not remove either integration automatically.
The remaining empty journal and lock file are harmless; no application text or
keystrokes are recorded by desktop setup.

## Verification and boundaries

```sh
cargo test --locked -p hyprcorrect-core desktop_setup
cargo build --locked -p hyprcorrect
python3 scripts/test-desktop-setup.py
python3 packaging/omarchy/tests/setup_security.py
```

The integration test uses a private home/XDG tree, GSettings keyfile backend and
D-Bus session. GIO launches only an owned argument-recording fixture to verify
desktop quoting, field-code expansion and webapp argument ordering. It checks
native combined setup, reruns, package refresh, persistent settings, an advertised
but unreachable accessibility socket (text and JSON status), and exact
uninstall. Unit tests cover user edits, edits by other tools, deleted files,
hidden overrides, nested desktop IDs, interrupted writes, symlinks/FIFOs, file
limits, permissions and concurrent setup.

Source files are capped at 64 KiB and read through no-follow, validated regular
file descriptors. Catalogue traversal stops at 8192 entries, 32 system roots per
catalogue, four directory levels and 16 MiB of declared file sizes. At most 512
files are managed; the journal is capped at 16 MiB before parsing/while writing.
External settings/bus calls use absolute executable paths, fixed argv, four-second
deadlines and 4 KiB limits on each output stream. Application launchers are parsed
as data and are never executed by setup itself.

The Linux Preferences section calls these same native commands through
`/proc/self/exe`, retaining the running executable's identity across a path
replacement. One background operation runs at a time, with a 60-second deadline
and 32 KiB limits on each output stream before decoding. Display text is capped
again after decoding, stripped of control/bidi formatting, and rendered literally.
Errors and timeouts remain visible with a retry command; interrupted desktop
changes retain the installer's recovery journal. UI interaction tests cover button
routing, both shells, disabled controls, worker failures, and output/time limits.
Setup/removal also refresh the status within that deadline, including after a
partial failure. Old badges are cleared while refreshing. Status JSON uses a
versioned schema, a 16 KiB limit before parsing, and at most 512 characters per
message. Valid JSON reports exit zero even if individual checks need attention;
consumers inspect the explicit states. The ordinary text status command retains
its nonzero exit when desktop checks need attention.

References: [Qt accessibility activation](https://doc.qt.io/qt-6/qaccessible.html),
[Chromium renderer flags](https://github.com/chromium/chromium/blob/main/docs/accessibility/overview.md),
[Desktop Entry Exec grammar](https://specifications.freedesktop.org/desktop-entry/latest/exec-variables.html),
and [UWSM environment configuration](https://github.com/Vladimir-csp/uwsm#configuration).
