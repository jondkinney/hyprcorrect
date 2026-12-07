# Fcitx5 and AT-SPI desktop input

Hyprcorrect reads the actual focused field through AT-SPI, then uses a matching
Fcitx5 context to replace the range before the caret. This addon is optional:
accessible range editing and verified selection/paste cover additional fields.
Bash/Zsh and agent editor integrations continue to own terminal drafts.

Fcitx surrounding text is a cache. `scripts/test-toolkit-input.py gtk` reproduces
stale text/caret data after navigation with the installed GTK input module.
Consequently the daemon never relies on that cache alone to locate a correction.
AT-SPI retains the exact accessible object across review, verifies the focused
field again, and checks the complete result after the writer finishes.

## Build and install

Requires CMake, a C++17 compiler, and Fcitx5 5.1+ development headers. On Arch the
headers come with `fcitx5`; GTK/Qt fixtures additionally need `fcitx5-gtk` and
`fcitx5-qt`. The Rust daemon loads `libatspi.so.0` from `at-spi2-core` on demand.

From a reviewed checkout, build the native module separately from Cargo:

```sh
cmake -S native/fcitx5 -B target/fcitx5 -DCMAKE_BUILD_TYPE=Release
cmake --build target/fcitx5 --parallel 2
cargo build --release --locked -p hyprcorrect
```

For a user-prefix installation, the absolute-library option is necessary because
Fcitx does not search arbitrary user library directories by default:

```sh
cmake -S native/fcitx5 -B target/fcitx5-local \
  -DCMAKE_BUILD_TYPE=Release -DCMAKE_INSTALL_PREFIX="$HOME/.local" \
  -DCMAKE_INSTALL_LIBDIR=lib -DHYPRCORRECT_FCITX_ABSOLUTE_LIBRARY=ON
cmake --build target/fcitx5-local --parallel 2
cmake --install target/fcitx5-local
```

Restart the existing Fcitx service after installing/updating the module; on this
Omarchy setup it is `systemctl --user restart omarchy-fcitx5.service`. Restart
Hyprcorrect after rebuilding its binary. A system package should instead use
`-DCMAKE_INSTALL_PREFIX=/usr`, the default relative library name and `DESTDIR`.
The shell `setup` command and `cargo install` do not build this C++ addon.

The module installs `lib/fcitx5/libhyprcorrect-fcitx5.so` and
`share/fcitx5/addon/hyprcorrect.conf` under the chosen prefix. Removing these
two files and restarting Fcitx disables it. It does not install another input
method daemon, change keyboard layouts, or require a separate Hyprland binding.

Apps must expose AT-SPI text and caret information. GTK/Qt input-method modules
and native Wayland IM support differ in surrounding-text coverage. The live
Chromium 152 fixture provided accessible text but no usable Fcitx surrounding
text with either Wayland text-input v1 or v3; its verified selection/paste path
passes instead. Chromium/Electron may need `--force-renderer-accessibility`.
Custom canvas controls and TUIs without accessible editable text still need an
editor integration; a terminal's rendered grid does not identify its draft.

The short-lived helper activates lazy accessibility bridges by subscribing to
focus events for the transaction's lifetime, discarding events without reading
or retaining them. It never subscribes to keyboard/text changes or reconstructs
text from event history. Publication of the app and focused field is allowed to
complete within the same bounded lookup; a screen reader need not already be
running. Applications must still enable their own accessibility implementation.

Writer's editable paragraphs work through the same AT-SPI transaction. They
report `EDITABLE`, `ENABLED` and `FOCUSED` without `SENSITIVE`; the latter is not
required. The helper distinguishes Unicode character offsets from UTF-16 units
using the actual text and reported length, rejects offsets inside a character,
and rechecks the encoding after insertion before setting the caret. Reads are
bounded by 8192 reported units / 32 KiB; replacements by 8192 UTF-16 units, so
introducing the first emoji cannot exceed an ambiguous editor's unit limit.
An unavailable field fails acquisition instead of returning a fake empty draft.
Uninspectable branches (such as stale menus or huge virtualized tables) do not
prevent lookup in other branches; total traversal time, depth and retained
object limits still apply.

GTK 4 reports `SENSITIVE` without `ENABLED`, so either state is accepted alongside
`EDITABLE` and verified focus. Qt range writes explicitly position the insertion
caret and use its UTF-16 insertion length. Gecko exposes padded Unicode and
acknowledges native EditableText mutations without applying them; the helper
decodes only the known padding and uses verified selection/paste. Spreadsheet
editors use paste to preserve their actual cell commit notifications.

Block editors such as Obsidian and Typora can put embedded-object placeholders
in the focused field. Hypertext links resolve the child at the actual caret;
the same focused container and paragraph must remain valid through apply.
Cross-block selections and unresolved caret links are refused, and pasted
selections are confirmed by copied bytes. No paragraph is chosen by matching
its text or guessing a child index.

Editor lookup starts in the active accessible window, not every window sharing
the application's PID. Chromium and its app windows can retain focused fields
in the background. The source window is retained and checked again on apply;
identical titles or drafts cannot redirect the transaction to another window.
Traversal accommodates up to 128 levels of layout containers (X's composer is
over 40 levels deep), while keeping the same total time and object limits.

Quickshell 0.3.1 has an upstream initialization bug that destroys Qt Quick's
accessibility hooks; its application can appear on the bus with zero windows.
Blip and other plugins hosted there need a Quickshell build containing
[upstream fix 916a0dd90c](https://github.com/quickshell-mirror/quickshell/commit/916a0dd90c).
Setting accessibility environment variables alone does not restore those hooks.

Inline images can remain beside corrected text, including Slack's emoji images.
Their accessibility object markers stay unchanged; a replacement that crosses,
removes or introduces such a marker is refused before modifying the field.

Run `hyprcorrect setup` for desktop accessibility and shell/TUI integration,
or `hyprcorrect desktop setup` to configure only desktop access. It enables
the toolkit setting, installs session environment files for systemd/UWSM,
and adds the renderer flag to supported application and autostart launchers,
including Omarchy webapp entries. See [setup details](../../docs/desktop-setup.md).

Slack Desktop 4.51.191 needs `--force-renderer-accessibility` on this system.
Its Electron renderer otherwise fails to expose editable text even when an
accessibility client is registered. Desktop setup maintains the flag in its
launcher. Fully quit Slack and reopen it through that launcher, or run
`slack --force-renderer-accessibility` directly. The isolated Slack fixture verifies range replacement
in its actual runtime using a local editor without signing in or sending messages.

The [local compatibility audit](../../docs/compatibility-audit.md) records exact
tested fields and remaining gaps, including Files' custom search control and
the limits of sensitive-field metadata. Toolkit coverage is not a guarantee for
every custom widget in applications using that toolkit.

An editable field can also be unavailable when the desktop accessibility bus
or the app's connection to it fails. Check
`systemctl --user status at-spi-dbus-bus.service` and its journal; an active
service alone does not guarantee that its advertised socket accepts connections.
If that bus is broken, restart it with
`systemctl --user restart at-spi-dbus-bus.service`, then fully quit and reopen
affected applications so they reconnect. Existing Chromium processes may retain
the failed connection even after the service recovers.

## Automated validation

All fixtures use synthetic text and local/offline correction. GUI tests sharing
a display must run sequentially because focus is part of the editor contract.
Prefer the private display wrapper for browser, editor and desktop tests:

```sh
python3 scripts/test-in-isolated-hyprland.py python3 scripts/test-browser-input.py
HYPRCORRECT_TEST_BROWSER=/usr/bin/brave python3 scripts/test-in-isolated-hyprland.py python3 scripts/test-browser-input.py
# Shared-process browser and app windows, including nested web composers.
python3 scripts/test-in-isolated-hyprland.py python3 scripts/test-webapp-input.py
HYPRCORRECT_TEST_COLD_A11Y=1 HYPRCORRECT_TEST_BROWSER=/usr/bin/brave python3 scripts/test-in-isolated-hyprland.py python3 scripts/test-webapp-input.py
# Exercise on-demand activation without the fixture's pre-existing client.
HYPRCORRECT_TEST_COLD_A11Y=1 HYPRCORRECT_TEST_BROWSER=/usr/bin/brave python3 scripts/test-in-isolated-hyprland.py python3 scripts/test-browser-input.py
python3 scripts/test-in-isolated-hyprland.py python3 scripts/test-firefox-input.py
python3 scripts/test-in-isolated-hyprland.py python3 scripts/test-electron-input.py
# Actual Slack runtime with a synthetic editor and an unsigned-in private profile.
python3 scripts/test-in-isolated-hyprland.py python3 scripts/test-slack-input.py
# Requires the Quickshell accessibility initialization fix described above.
python3 scripts/test-in-isolated-hyprland.py python3 scripts/test-quickshell-input.py
python3 scripts/test-in-isolated-hyprland.py python3 scripts/test-typora-input.py
HYPRCORRECT_TEST_DESKTOP=1 python3 scripts/test-in-isolated-hyprland.py python3 scripts/test-accessibility.py
# Repeat with draw, impress and math for their actual document editors.
HYPRCORRECT_TEST_OFFICE_WAYLAND=1 python3 scripts/test-in-isolated-hyprland.py python3 scripts/test-office-input.py calc
# Native widget families on private Xvfb: gtk3, gtk4, qt or qml.
python3 scripts/test-widget-input.py gtk4
# Installed-app controls on private Xvfb; supported cases are listed in the script.
python3 scripts/test-app-input.py nautilus-location
python3 scripts/test-app-input.py nautilus-search
```

The nested compositor needs a running Hyprland session, Python PyGObject,
`wayland-scanner`, a C compiler and the `wayland-client`/`xkbcommon` development
files. It briefly opens a nested surface, replaces that with a headless output,
and confines subsequent clipboard and keyboard operations to the private seat.
Its own bus and accessibility client keep GUI bridge activation reproducible.
The Firefox fixture uses a loopback-only page; Obsidian uses a private vault;
Typora verifies a disposable file using ordinary UI keys. Xvfb application
fixtures additionally need `python-xlib`; the PDF fixture needs Python Cairo.
Calc and Math should use the private Wayland wrapper above.

Individual fixtures can also run directly on a development desktop:

```sh
cargo build --locked -p hyprcorrect
# Real Fcitx D-Bus frontend, private bus/runtime; no graphical session needed.
python3 scripts/test-fcitx-input.py
# Real GTK 3 and Qt 6 widgets/input modules, private bus/runtime.
python3 scripts/test-toolkit-input.py gtk
python3 scripts/test-toolkit-input.py qt
# AT-SPI range editing and floating review, private test daemon/bus/runtime.
HYPRCORRECT_TEST_DESKTOP=1 python3 scripts/test-accessibility.py
# Isolated Chromium address bar/local page on the running desktop/Fcitx service.
python3 scripts/test-browser-input.py
# Isolated LibreOffice profile and disposable Writer document.
python3 scripts/test-writer-input.py
# Same Writer checks on Xvfb/private D-Bus, without touching desktop focus.
HYPRCORRECT_TEST_HEADLESS=1 python3 scripts/test-writer-input.py
```

Protocol tests require `python-gobject`, D-Bus and the native build. GTK fixtures
also need GTK 3; Qt fixtures need PySide6. The browser fixture needs Chromium,
`python-websockets`, `wl-clipboard` and Hyprland. The addon is optional for browser
paste tests; real input-module fixtures require it.
It leaves existing browsers running and restores its temporary clipboard offers.
The Writer fixture needs LibreOffice, Python UNO and PyGObject, and Hyprland.
UNO seeds and verifies only the private document; edits use the native helper.
Its headless mode uses Xvfb instead of Hyprland; `HYPRCORRECT_TEST_XVFB` can
select an alternate Xvfb binary. The private display and accessibility bus stop
after the test, and neither mode changes the user's LibreOffice profile.
`HYPRCORRECT_TEST_BINARY` selects a release binary; `HYPRCORRECT_FCITX_BUILD`
selects another native build directory for the private Fcitx fixtures.

Coverage includes Unicode and length-changing edits, preserved suffixes,
multiline text, stale snapshots/carets, focus changes and identical neighboring
fields, review focus return, protected/selected/oversized inputs, sealed-file
validation, foreign transaction owners, and frontends that ignore deletion.
GTK TextView tags and Chromium rich-text formatting outside the range survive.
Writer checks include missing `SENSITIVE` state, UTF-16 emoji offsets, insertion
and removal of the first emoji, neighboring paragraphs and formatting, changed
text/carets, identical paragraphs, and refusal of existing selections.
Chromium address-bar checks cover word/sentence corrections, length changes,
and caret/suffix preservation without submitting a search or navigating.
Chromium emits input events and supports native undo; clipboard MIME formats
survive the temporary replacement offer. Emoji cases verify selected bytes by
copying when Chromium reports inconsistent selection offsets. Clipboard checks
also cover ownership changes and restoration on parent EOF/cancellation.
The headless native protocol suite runs
in Linux CI; the GUI fixtures are explicitly invoked on a graphical session.

## Native contract

The addon registers `/hyprcorrect/input` on `org.fcitx.Fcitx5`, with interface
`io.github.jondkinney.Hyprcorrect.Input1`:

- `Acquire(u version)` returns `(t token, s text, u characterCaret, s frontend)`.
- `Apply(t token, u startCharacter, h sealedReplacementFd)` deletes from start
  to the original caret and commits the replacement in one IM event transaction.
- `Check(t token)` returns waiting (0), verified (1), or invalidated (2).
- `Cancel(t token)` drops the transaction and retained text.

One bounded snapshot is retained for at most 120 seconds, tied to the requesting
unique D-Bus sender. Focus/reset/destruction/capability/text/geometry events
invalidate it. Applying permits the frontend's cursor/text acknowledgement;
success requires actual reported text and caret to match, not just the local
Fcitx cache being optimistically updated. The addon accepts only sealed memory
files of at most 4000 bytes and rejects protected inputs and active composition.
It observes no key events and runs no provider/network work.

The Rust Fcitx child authenticates the service UID and pins its unique bus owner.
The AT-SPI child revalidates its retained field before asking the Fcitx child to
apply. Separate child processes keep libatspi's GLib state and zbus's runtime
apart. All desktop helper framing and lifetimes are bounded; see
[`DESIGN.md`](../../DESIGN.md#native-input-boundaries).
