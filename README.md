# HyprCorrect

Keyboard-driven spelling and typo correction for the whole desktop.
Correct the word or sentence before the cursor. Supported Linux text fields
and Bash/Zsh/agent integration use the actual editor text and cursor. Linux
corrections require a supported input adapter; no typing history is retained.

Hyprland-first on Linux, with a sibling macOS backend (CGEventTap
capture, `CGEvent` synthetic input, a Carbon global hotkey, and an
`NSStatusItem` menu-bar item — see [`DESIGN.md`](DESIGN.md) for the
platform interface). Windows is a stub.

Site: <https://hyprcorrect.com>

## Highlights

- **Direct input access** for supported Linux text fields through AT-SPI,
  with Fcitx5, accessible range editing, or verified selection/paste for
  replacement, and Bash/Zsh prompts through small shell widgets. Correct
  recalled or pasted input after cursor movement without counting backspaces.
- **No Linux typing-history fallback**: unsupported fields report that editable
  text is unavailable. Keyboard monitoring is limited to modifier state and
  explicit shortcut recording in Preferences.
- **Configurable chord(s)**: `fix-last-word`, `fix-last-sentence`,
  and a `review` popup are each bindable to any
  Ctrl / Shift / Alt / Super combination plus a key, recorded
  directly in Preferences (the daemon mediates the recording over
  IPC so Super-containing chords work too).
- **Three correction providers**:
  - `spellbook` — bundled, offline, instant (Hunspell-compatible
    en_US dictionary).
  - `languagetool` — POST to a self-hosted LanguageTool server's
    `/v2/check`. Preferences ships a one-click "Install with Docker"
    convenience that pulls a reviewed `erikvl87/languagetool` image digest
    and runs it locally on the port in your URL.
  - `llm` — Anthropic Messages API (Haiku by default); the key
    lives in the OS keychain.

  Any provider failure (no key, network error, LanguageTool down)
  falls back to spellbook and fires a desktop toast so the chord
  never silently no-ops.
- **Privacy blocklist** — pick running apps from a dropdown
  (populated from `hyprctl clients`, with `.desktop` icons and
  display names) where desktop correction shortcuts should be disabled.
- **Pause control + clean shutdown** from the tray; the daemon
  uninstalls its Hyprland keybind on exit and removes its PID
  file so dev rebuilds don't accumulate stale binds.

## Install

### From the AUR (recommended on Arch)

```sh
yay -S hyprcorrect          # builds from the latest tagged release
# or
yay -S hyprcorrect-bin      # prebuilt binary from the GitHub release
```

PKGBUILDs live in [`packaging/aur/`](packaging/aur),
[`packaging/aur-bin/`](packaging/aur-bin), and
[`packaging/aur-git/`](packaging/aur-git).

### From crates.io

```sh
cargo install --locked --version 0.6.0 hyprcorrect
hyprcorrect install-desktop   # register the icon + launcher entry
```

`cargo install` drops only the binary in `~/.cargo/bin` — no icon, no
`.desktop` entry — so on its own hyprcorrect won't appear in launchers
or file managers. `install-desktop` writes the app icon and `.desktop`
entry into your XDG data dir. The daemon also does this automatically on
its **first launch** (once — not on every start), so running the command
is optional: use it when you want the launcher entry before that first
run, or to refresh the icon and entry after a rebuild.

### Development builds

Moving branches are intentionally not an installation path: they do not bind
the built bytes to a reviewed release. Contributors should check out a specific
commit they have reviewed and use Cargo's lockfile for local builds.

On **Linux** you also need the runtime dependencies the AUR packages
declare: `hyprland`, `libxkbcommon`, `libsecret`, `dbus`, `wayland`,
`libglvnd`, `fontconfig`, `freetype2`, `at-spi2-core`, and
`gsettings-desktop-schemas`, and Python 3 for setup/TUI integration.
Unavailable or unsupported fields cannot be corrected.
The optional [Fcitx5 addon](native/fcitx5/README.md) adds input-method range
replacement. It is built separately from Cargo and requires Fcitx5 5.1+.
After installing on Linux, run `hyprcorrect setup` as your normal desktop user.
It enables desktop accessibility and Bash/TUI integration; use
`hyprcorrect setup --shell zsh` for Zsh. Log out and back in for session settings,
and fully quit/reopen affected apps for their new launcher flags. See
[desktop accessibility setup](docs/desktop-setup.md) for supported launchers,
repair, and removal.

On **macOS** there are
no extra runtime dependencies — capture/emit/hotkey/tray are built
against the system frameworks (Core Graphics, AppKit, Carbon) — just
the two TCC permissions below. Rust 1.85+ is required.

## Setup

1. **Add yourself to the `input` group** so the daemon can read
   `/dev/input/event*` for modifier release and shortcut recording:

   ```sh
   sudo usermod -aG input "$USER"
   ```

   …and log back in. (`getent group input` should now show your
   user.)

2. **Start the daemon.** Run `hyprcorrect` in a terminal, or enable
   *Behavior → Start at login* in Preferences — that drops a
   `~/.config/autostart/hyprcorrect.desktop` entry so the daemon
   launches with your session.

3. **Press Ctrl+Shift+Alt+Super+F** in any window to fix the last
   word. The default chord is configurable in *Preferences →
   Hotkeys* (right-click the tray icon → *Open Preferences…*).

### Omarchy bar companion

Omarchy/Quickshell users can install the repository as a native bar widget:

```sh
omarchy plugin add https://github.com/jondkinney/hyprcorrect.git --enable
~/.config/omarchy/plugins/io.github.jondkinney.hyprcorrect/setup
```

The companion requires Hyprcorrect itself to be installed and the daemon to be
running. The explicit `setup` command runs `hyprcorrect setup`: it configures
desktop accessibility and supported Chromium/Electron and Omarchy webapp
launchers, then enables Bash shortcuts and configured TUI launchers by
adding one managed block to `~/.bashrc`, using the installed binary's absolute
path. It backs up changes,
preserves your other settings and file permissions, and is safe to rerun.
Open a new terminal afterward. Session accessibility settings require logging
out and back in; affected apps must fully quit/reopen to use their launcher flags.
It requires a Hyprcorrect build that supports the native `setup` command;
it does not install system packages or build the daemon.
For a custom binary, pass `setup --binary /absolute/path/to/hyprcorrect`.

Remove only the bar companion without touching Hyprcorrect's config or binary with:

```sh
omarchy plugin remove io.github.jondkinney.hyprcorrect --yes
```

To also disable Bash integration in future shells, run
`hyprcorrect input uninstall bash` before removing the binary. This removes
only the managed block; backups, other shell settings and the shared agent
launcher files remain intact. Other configured shells can still use them.
`hyprcorrect desktop uninstall` separately restores desktop accessibility
settings and launcher changes. Launchers edited since setup keep those edits;
only the flag setup added is removed.

While the widget's bounded native bridge is attached, Hyprcorrect marks its
StatusNotifier tray item passive so only the Quickshell icon is shown. If the
widget or shell exits, the existing tray icon returns within 500 ms. Left-click
the bar icon for pause/resume, Default and Smart provider routing, Vim review
mode, and the current keybindings; middle-click toggles pause and right-click
opens the full Preferences window.

### macOS

Install with the version-pinned Cargo command above, then run `hyprcorrect`;
it appears as a menu-bar item, not a Dock app.

On **macOS 13+ the only permission you grant is Accessibility**
(*System Settings → Privacy & Security → Accessibility*). That single
grant covers both halves of what hyprcorrect does — watching keystrokes
(the capture tap) and typing the correction (synthetic events) — so
hyprcorrect usually never even appears in the separate Input Monitoring
list. On launch it fires the Accessibility prompt; just enable
hyprcorrect there. (On older macOS 11–12 the capture tap needs the
separate **Input Monitoring** grant as well, since the two aren't
unified yet.)

Both capabilities are latched at process start, so a grant that lands
while hyprcorrect is already running can't activate them in place.
**You don't need to restart it manually, though** — the daemon watches
for the grant and relaunches itself automatically the moment you enable
Accessibility (from the `.app` it reopens the bundle; a `cargo run` dev
build re-spawns the binary). Toggle it on and corrections start working
within a second or two.

The trigger chord's *Super* is ⌘; the default
`Ctrl+Shift+Alt+Super+F` is `⌃⇧⌥⌘F`. Because the chord is a Carbon
`RegisterEventHotKey`, the OS intercepts it, so it never leaks into the
focused app. Focus is tracked at the **app** level (per-bundle-id
buffers) on macOS, so the privacy blocklist takes bundle identifiers
(`com.apple.Terminal`).

## Usage

| Action | Default chord | What it does |
|---|---|---|
| **Fix last word** | `Ctrl+Shift+Alt+Super+F` | Corrects the word before the cursor using the *Default* provider. Linux reads the actual supported field or shell/agent draft. |
| **Fix last sentence** | `Ctrl+Shift+Alt+Super+S` | Sends the last sentence through the *Smart* provider (LLM, LanguageTool, or spellbook). |
| **Review correction** | `Ctrl+Shift+Alt+Super+R` | Same as above, but shows a popup with the proposed correction first. Press Enter to apply or Esc to cancel. |

Set `HYPRCORRECT_CHORD=CTRL+J` (for example) to override
*fix-last-word* for one-off dev runs without editing the config.

### Direct correction at a shell prompt

The Omarchy `setup` command configures Bash persistently. Outside Omarchy,
run `hyprcorrect input install bash` (or `zsh`); Zsh uses `$ZDOTDIR/.zshrc`
when set. Each changed profile gets a private sibling backup named
`.bashrc.hyprcorrect-backup-<id>` or `.zshrc.hyprcorrect-backup-<id>`.
Setup refuses symlinks, unsafe file permissions, oversized profiles and damaged
integration markers without replacing the profile. A guarded source block lets
new shells start normally if the binary is later removed.

For a single session, source the widget directly:

```bash
source <(hyprcorrect input init bash)
```

```zsh
source <(hyprcorrect input init zsh)
```

Use your configured **desktop word/sentence chords** in a supported Linux
terminal, or **Ctrl+Alt+F** for a word and **Ctrl+Alt+G** for a sentence without
the daemon. **Ctrl+Alt+R** reviews the sentence before the cursor, and
**Ctrl+Alt+L** opens a review using the LLM. The configured desktop Review and
Escalate chords reach the same widgets. Each action is one chord. The earlier Ctrl+X Ctrl+F/G bindings
remain available for compatibility. The widgets work with history recall, pasted input and cursor
navigation. The widget reads the shell's actual buffer and cursor, calls the
configured provider, and assigns the result back to the line editor without
executing the input. Text after the cursor and trailing whitespace are preserved;
word corrections also preserve trailing punctuation. Newlines are hard correction
boundaries.

The widget owns the line while it waits; subsequent keystrokes are handled by
the shell afterward. Input travels over bounded stdin/stdout, never as shell
code. Bash byte offsets and Zsh character offsets are converted explicitly.
These bindings apply at shell prompts, not inside programs with their own
input editors. They run on demand and do not require the capture daemon.

### TUI draft correction in Linux terminals

The installer enables correction for normal `codex`, `claude`, `kimi`,
`opencode`, `pi`, and `crush` commands. They share a configurable external-editor
bridge. After sourcing the Bash or Zsh integration, launch or resume as usual:

```bash
codex --yolo           # or: codex resume --yolo / codex fork
claude                 # or: claude --resume
kimi
opencode
pi
crush
```

All arguments pass through unchanged, including future CLI options. Whenever
stdin and stdout are terminals, the launcher attaches the bridge; it does not
guess whether an argument starts a prompt. TTY invocations of `exec`, help and
version also get the bridge. Piped or redirected stdin/stdout bypass it, as does
an explicit `HYPRCORRECT_DISABLE=1 codex ...`.

Setup installs private executable launchers in
`${XDG_DATA_HOME:-$HOME/.local/share}/hyprcorrect/bin` and the shell integration
puts that directory first on PATH. This also covers `env codex`, `command codex`,
scripts and multiplexer children that inherit this PATH. Shell functions cover
normal commands even when a tool version manager subsequently reorders PATH.
Existing aliases, functions and completion registrations are preserved; their
commands can use the PATH launchers too. Original agent binaries are untouched.
An absolute path to an original binary, or a separately configured PATH that
bypasses the launchers, cannot attach the bridge automatically.

The equivalent explicit command is `hyprcorrect input run -- codex [arguments]`.
Use `--profile NAME` for a custom executable path, or repeated `--editor-key`
options for a compatible TUI without a profile. `htui` is a shell shorthand for
`hyprcorrect input run`. The older `input agent` command and `hcodex`, `hclaude`, and
`hkimi` names remain available. Existing agent processes must be relaunched or
resumed after sourcing the integration; sourcing Bash cannot attach to an
already-running agent. In an existing multiplexer pane, source `~/.bashrc` and
restart the agent in that pane. The multiplexer server can keep running.

Use the same desktop correction chords, or **Ctrl+Alt+F/G**, in the agent's
prompt. You can navigate or recall/paste a draft before correcting it. The
wrapper marks the current cursor on demand, obtains the full draft through
the application's external-editor handoff, and replaces only the word or
sentence before that cursor. It never submits the prompt. Ordinary keystrokes
are forwarded without building or storing a typing history. Input waits while
the correction runs. **The app's editor shortcut still opens your usual editor**
when a correction is not in progress, provided the terminal or multiplexer
passes that key through.

**Review** and **Escalate** also use the agent's actual draft, via **Ctrl+Alt+R/L**
or the configured desktop chords. Review opens a centered floating window for the
sentence before the cursor; Apply returns your reviewed edit to that draft and
Cancel restores the original. Earlier sentences and text after the cursor are
preserved. Ask LLM (or the desktop Escalate chord while the popup is focused)
rechecks that same original sentence. Escalate can also open an LLM review
directly from the prompt. Each terminal review keeps its state in memory and
expires without applying after five minutes. Existing bridges pick up the
installed native build for each new correction or review, keeping that build
fixed until the operation finishes. Daemon startup and the installer migrate
older managed bridge launchers; `hyprcorrect input refresh` does this explicitly.
Changes to a TUI profile's editor-key sequence still require relaunching the agent.

The apps commonly put the caret at the **end of the draft** after reloading it.
Codex and Crush also trim whitespace during their own editor reload. These app behaviors
remain visible; Hyprcorrect does not guess a cursor position from terminal rows.
Use correction in the prompt's insert mode, outside approval dialogs or pickers.
If the editor handoff fails, submission is held. Press the correction shortcut
again, or the app's complete editor shortcut, to recover the draft. Correction is capped at 32 KiB, with bounded cleanup of
larger drafts up to 512 KiB. Python 3 at `/usr/bin/python3` is required on Linux.

Kimi's newer CLI uses Ctrl+G for its editor handoff; the older Python CLI uses
Ctrl+O and needs `hyprcorrect input agent kimi-cli -- [arguments]`. A Kimi editor
selected with `/editor` takes precedence over `$VISUAL`: clear `[editor].command`
in `tui.toml` (older CLI: `default_editor` in `config.toml`) to use the launcher's
editor. Pi's `externalEditor` setting must also be unset to use its environment
fallback. Every built-in profile has automated contract tests; real installed-app
verification currently covers Codex 0.153.1 and Claude Code 2.1.260.

The desktop daemon forwards Ctrl+Alt+F/G into Ghostty, Foot, Alacritty, Kitty,
WezTerm, Konsole, and GNOME Terminal. The focused shell or wrapped agent consumes
the request; terminal correction requires that integration. The adapter runs
inside each pane and does not depend on a multiplexer-specific control API.
Automated, unsubmitted-draft tests cover Codex and Claude Code in Herdr 0.8.2
(including persistent sessions), tmux 3.7c, Zellij 0.45.1 and Linux cmux TUI
(`cmux-tui-linux-x64` package 0.11.0). The separate macOS cmux GUI is untested.
Custom multiplexer bindings must pass Ctrl+Alt+F/G to the active pane. Zellij's
default Ctrl+G lock binding affects opening your editor manually; correction
invokes the editor inside the pane and does not need that outer binding changed.
Other compatible TUIs can be added through `~/.config/hyprcorrect/tui-profiles.toml`
without rebuilding or writing an adapter. Run `hyprcorrect input profiles` to
inspect the catalog. See the [TUI bridge guide](docs/tui-bridge.md) for profiles,
custom shortcuts, compatibility requirements and contributor tests.

Configure desktop chords in Preferences. A physical Hyper key
usually includes Shift already, so Hyper+F and Hyper+Shift+F cannot be separate
actions with that mapping; Hyper+F/G is one possible pair.

Editor contracts: [Codex](https://github.com/openai/codex/blob/rust-v0.153.1/codex-rs/tui/src/external_editor.rs),
[Claude Code](https://code.claude.com/docs/en/interactive-mode),
[Kimi](https://moonshotai.github.io/kimi-code/en/reference/keyboard.html),
[older Kimi CLI](https://moonshotai.github.io/kimi-cli/en/reference/keyboard.html).

### Limits of direct desktop access

The Linux daemon forwards terminal shortcuts to the focused shell or agent.
In other applications it reads the focused editable AT-SPI field in the active
window's process, including multiline fields. The same accessible object remains
open during correction/review; applying requires that exact field, its original
text and caret to be focused again. Reviews expire after two minutes. Fields
identified as passwords, common all-mask values,
read-only fields, existing selections, terminal screens, fields above 8192
reported text units / 32 KiB, and unavailable accessibility interfaces are refused.

The writer first tries the optional Fcitx5 addon when its surrounding-text cache
matches the live field and caret. Otherwise it uses AT-SPI range deletion and
insertion, or AT-SPI's exact-range selection followed by a directed Ctrl+V.
Inconsistent selection offsets (observed around emoji in Chromium) require a
Ctrl+C readback matching the intended range before pasting.
The paste route temporarily owns the regular clipboard and restores all its
formats (at most 32 formats / 8 MiB), unless another application has copied
something newer. It refuses before editing if it cannot preserve the clipboard.
Every route checks the resulting text and caret; an unverified edit is reported
and is never retried automatically through another writer.

GTK 3/4, Qt Widgets/Quick, Chromium, Brave, Firefox, LibreOffice, Obsidian and
Typora have automated fixtures. The [local compatibility audit](docs/compatibility-audit.md)
lists the exact controls checked, additional desktop apps, and remaining gaps.
Browser tests verify actual input events and retained formatting; Chromium also
covers undo and clipboard restoration. Spreadsheet edits use verified paste
so the corrected cell commits to the document. Writer and block editors expose
individual paragraphs: the helper follows accessible caret links and retains
the chosen paragraph's identity, preserving surrounding text. Unicode character
and UTF-16 offsets are derived from the editor's reported text and length.
Applications must expose usable accessibility text and caret information;
`hyprcorrect desktop setup` adds `--force-renderer-accessibility` to supported
Chromium/Electron launchers. `hyprcorrect desktop status` checks settings and
detects launchers needing setup; rerun setup after installing or updating apps.
Fcitx alone cannot
guarantee a current caret: the GTK fixture reproduces a stale surrounding-text
cache after cursor movement. See the [addon and test guide](native/fcitx5/README.md).

Unsupported fields are left untouched; there is no Linux typing-history
fallback or counted backspace deletion. The macOS backend retains its separate
legacy typing buffer and synthetic input implementation.

Compatible terminal applications need only an external-editor profile. Apps
without that contract need another explicit editable-buffer integration. Desktop
selection/paste is restricted to verified editable accessibility fields; a
terminal selection is not an editable shell or agent draft.

## Preferences

Run `hyprcorrect prefs` or click *Open Preferences…* in the tray.

On Linux, saved LLM API keys use the desktop's persistent Secret Service
keychain. Omarchy includes GNOME Keyring by default. Other Linux installations
need a running Secret Service provider, such as GNOME Keyring or compatible
KWallet; `libsecret` alone is only a client library. The collection must be
unlocked. Preferences reports failed reads beside the key field and offers
**Retry keychain**. Save writes and reads back the key before reporting success.
Keys remain outside `config.toml`. Existing keys from older Linux builds are
migrated from the kernel keyring when still available; those lost on reboot
must be entered again. Keyless custom endpoints remain usable without a keychain.

For local LanguageTool, Docker status checks never request authentication.
On Omarchy installations with a restricted Docker socket, **Install / Start
(authenticate)** asks through the system authentication dialog. Start, Stop,
Remove and n-gram changes use the same explicit authorization path. An existing
Hyprcorrect container is started instead of replaced during Install / Start.
These actions use the local system socket and do not change Docker group
membership. Normal accessible Docker contexts keep their existing behavior.

- **Hotkeys** — record a chord for each action by clicking the chip
  and pressing the combo (Esc cancels). The daemon temporarily
  releases its bind during capture so the chord you're recording
  isn't intercepted.
- **Providers** — pick the *Default* and *Smart* providers,
  configure the LLM (backend, model, API key — stored in the OS
  keychain) and LanguageTool (URL plus the one-click Docker
  installer).
- **Behavior** — start at login, review mode and word definitions. Legacy
  backspace/typing delay controls are shown only on macOS. Linux input adapters
  replace actual editor ranges and do not use those timing settings.
- **Accessibility** (Linux) — check desktop status, enable/repair accessibility,
  run full setup with Bash or Zsh integration, or remove desktop changes.
  Desktop setup, the selected shell's saved startup block, and TUI launchers
  report their status separately; existing app/terminal sessions are not tested.
  Actions run in the background with copyable results and apply immediately,
  independently of Save/Cancel. See [desktop setup](docs/desktop-setup.md).
- **Privacy** — app blocklist. The dropdown shows window classes
  reported by `hyprctl clients`, with icons and display names
  resolved from your `.desktop` registry; there's also a manual
  text-entry field for apps that aren't running yet.
- **About** — version, source link, license.

Save writes the config to disk, persists the API key to the OS
keychain, and sends `SIGHUP` to the running daemon so it picks up
the change without a restart.

## Troubleshooting

**The chord doesn't do anything.** Check the daemon is running:
`pgrep -ax hyprcorrect`. Check the bind is installed:
`hyprctl binds | grep -i hyprcorrect`. If the chord echoes its raw
escape sequence (e.g. `^[[102;8u`) into a terminal, Hyprland isn't
intercepting it — make sure the daemon has been signaled to install
the bind (re-save from Preferences, or restart the daemon).

**Capture sees no keys.** Verify you're in the `input` group:
`groups | grep input`. The session group list is set at login —
`sudo usermod -aG input "$USER"` requires logging out and back in.
The daemon prints a clear error if it can't read `/dev/input/event*`.

**Tray icon disappears when paused.** Without the Omarchy companion, the daemon
stays SNI-active and swaps the icon glyph, so Pause keeps the tray entry visible.
With the companion attached, the SNI item is intentionally passive because the
native Quickshell icon has replaced it.

**Provider failed silently.** Provider errors (LLM network failure,
missing API key, LanguageTool unreachable) raise a desktop
notification via `notify-send` and the daemon falls back to
spellbook. Install `libnotify` if no toast appears.

**LanguageTool URL maps to the wrong port.** The Docker installer
parses the host port out of *Providers → LanguageTool → URL* — so
set the URL first (e.g. `http://localhost:8081`), then click
*Install with Docker*. The button is disabled until the URL has
an explicit port.

## Architecture

The full design — per-OS interface contract, signal protocol, IPC
shape — is in [`DESIGN.md`](DESIGN.md). Briefly:

- A **4-crate workspace**: `hyprcorrect-core` (pure logic),
  `hyprcorrect-platform` (per-OS capture / emit / hotkey / tray /
  focus), `hyprcorrect-ui` (platform-independent egui),
  `hyprcorrect` (the binary).
- Linux: `evdev` modifier state, `xkbcommon` shortcut recording, editor-owned
  shell/agent drafts and optional AT-SPI fields, `hyprctl eval` + `hl.bind`
  for Lua configs (with `hyprctl keyword bind` for legacy configs)
  whose `exec` raises `SIGUSR1` on the daemon,
  `ksni` tray, `keyring` for secrets, egui prefs.
- macOS mirrors that interface under
  `crates/hyprcorrect-platform/src/macos/`: a listen-only `CGEventTap`
  for capture (Input Monitoring), `CGEvent` +
  `CGEventKeyboardSetUnicodeString` for emit (Accessibility), Carbon
  `RegisterEventHotKey` for the trigger (which raises `SIGUSR1`, so the
  signal protocol is shared), `NSWorkspace.frontmostApplication` for
  app-level focus, and an `NSStatusItem` menu bar. AppKit runs on the
  main thread (`bootstrap_main`) with the daemon loop on a worker. The
  daemon shares provider/configuration logic through a `backend` alias; its
  legacy text tracking is compiled only on macOS.

## Checking input integration

```sh
cargo fmt --check
cargo clippy --workspace --all-targets --all-features --locked -- -D warnings
cargo test --workspace --all-features --locked
cargo build --locked -p hyprcorrect
python3 scripts/test-input-integration.py
```

The shell tests use temporary configuration and real Bash/Zsh prompts. Zsh
tests are skipped if it is unavailable. To exercise AT-SPI with a disposable
GTK entry in a graphical session, run `python3 scripts/test-accessibility.py`
(requires Python GObject, GTK 3 and `at-spi2-core`). It uses a private
accessibility bus and verifies replacements, changed text/carets, selections
and password fields. Set `HYPRCORRECT_TEST_BINARY` to test a release binary.
Add `HYPRCORRECT_TEST_DESKTOP=1` to also verify desktop routing, live chord
reload, accessible review apply/cancel, and stale/unsupported input with a
private test daemon. It temporarily uses two unbound function-key chords.

The [desktop backend test guide](native/fcitx5/README.md#automated-validation)
also covers the real Fcitx frontend protocol (run in Linux CI), GTK/Qt input
modules, browser address-bar/input/textarea/contenteditable fixtures, Office
documents, GTK/Qt widget families and additional real desktop applications.
The reusable isolated Hyprland wrapper keeps test input and clipboard operations
on a private display; native widget tests can use Xvfb.

## License

Dual-licensed under either of [MIT](LICENSE-MIT) or
[Apache-2.0](LICENSE-APACHE) at your option.

The bundled `en_US` spelling dictionary is vendored from
[wooorm/dictionaries](https://github.com/wooorm/dictionaries) (derived
from SCOWL) under its own permissive license — see
[`crates/hyprcorrect-core/dictionaries/en_US/LICENSE`](crates/hyprcorrect-core/dictionaries/en_US/LICENSE).
