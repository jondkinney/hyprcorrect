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

## Automated validation

All fixtures use synthetic text and local/offline correction. GUI tests should
run sequentially because focus is part of the editor contract.

```sh
cargo build --locked -p hyprcorrect
# Real Fcitx D-Bus frontend, private bus/runtime; no graphical session needed.
python3 scripts/test-fcitx-input.py
# Real GTK 3 and Qt 6 widgets/input modules, private bus/runtime.
python3 scripts/test-toolkit-input.py gtk
python3 scripts/test-toolkit-input.py qt
# AT-SPI range editing and floating review, private test daemon/bus/runtime.
HYPRCORRECT_TEST_DESKTOP=1 python3 scripts/test-accessibility.py
# Isolated Chromium profile/local page on the running desktop/Fcitx service.
python3 scripts/test-browser-input.py
```

Protocol tests require `python-gobject`, D-Bus and the native build. GTK fixtures
also need GTK 3; Qt fixtures need PySide6. The browser fixture needs Chromium,
`python-websockets`, `wl-clipboard`, Hyprland, and the installed/running addon.
It leaves existing browsers running and restores its temporary clipboard offers.
`HYPRCORRECT_TEST_BINARY` selects a release binary; `HYPRCORRECT_FCITX_BUILD`
selects another native build directory for the private Fcitx fixtures.

Coverage includes Unicode and length-changing edits, preserved suffixes,
multiline text, stale snapshots/carets, focus changes and identical neighboring
fields, review focus return, protected/selected/oversized inputs, sealed-file
validation, foreign transaction owners, and frontends that ignore deletion.
GTK TextView tags and Chromium rich-text formatting outside the range survive.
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
