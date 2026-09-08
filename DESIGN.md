# hyprcorrect — Design

**Status:** implemented; platform coverage and limits are described below.

## What it is

hyprcorrect is a keyboard-driven spelling/typo corrector for the whole
desktop. Press a hotkey and the word — or sentence — you just typed is
checked and fixed in place, in whatever application has focus, terminals
included. A second hotkey opens a small popup with suggestions you
navigate and apply by keyboard. No mouse, no right-click menus.

It is the fourth in a family of cross-platform Rust desktop utilities
(alongside `tensaku`, `vernier`, `mousehop`) and follows their
conventions. **`vernier` is the structural template.**

Targets: macOS and Linux/Wayland (Hyprland is the primary target), built
together from day one; Windows scaffolded as a stub.

## Goals / non-goals

**Goals**

- Fix the last word / last N words / last sentence with a single
  keypress, in place.
- Work in *any* focused app, terminals included.
- Fully keyboard-driven, including the suggestion popup.
- Pluggable correction backends; offline by default.
- Simple egui config GUI: rebind hotkeys, pick and configure providers.
- One codebase, both platforms.

**Non-goals (for now)**

- Live as-you-type checking or squiggly underlines. hyprcorrect acts
  only on the hotkey.
- Editing terminal output/scrollback or arbitrary unsupported TUI input.
- Grammar rewriting / style. Spelling and typos are the scope; grammar
  is whatever the chosen provider happens to offer.
- Windows as a shipping target initially.

## Acquiring text and replacing a verified range

The Linux input layer requires an editor-owned snapshot: text,
cursor offset and the identity of the input being edited. The selected word
or sentence ends at or before the cursor. Trailing whitespace and all text to
the right remain intact; word corrections also preserve trailing punctuation.
Newlines are hard boundaries. The existing
spelling providers and review UI consume that range.

- Bash uses `READLINE_LINE` / `READLINE_POINT`; Zsh uses `BUFFER` / `CURSOR`.
  `hyprcorrect input init bash|zsh` prints widgets bound to Ctrl-Alt-F/G, also
  forwarded by the daemon. The synchronous widget retains ownership
  of the input until it applies the bounded response.
- Linux agent wrappers use each agent's external-editor handoff. An on-demand
  random, zero-width cursor marker identifies the original caret in the full
  draft. No ordinary input history is recorded. The native helper removes the
  marker before provider work and atomically checks the file revision before
  replacing it. The application's own editor reload places the caret at the end.
- On Linux the global chords probe AT-SPI in a short-lived native child, scoped
  to the active window's process. The child retains the same accessible object
  across a provider call or review and rereads its state before applying. It
  supports editable Text interfaces, including multiline fields and those
  without EditableText. Password fields, selections and terminal screen buffers
  are refused. No AT-SPI library is required to load the main daemon.
- The writer tries Fcitx5 only when its surrounding text exactly matches the
  fresh accessible field at the same caret (allowing truncated IM context).
  A separate child talks to the optional C++ addon, which deletes/commits in
  one input-method transaction and waits for a real frontend acknowledgement.
  **Fcitx is not a standalone desktop reader**: a real GTK fixture demonstrates
  stale cached text/carets after navigation. AT-SPI supplies live field identity.
- Without a matching IM context, EditableText deletes/inserts only the range
  before the caret. A Text-only field uses AT-SPI selection of that exact range
  and a directed Ctrl+V after field, selection and clipboard revalidation.
  If reported selection offsets are inconsistent, the helper pins those offsets
  as opaque selection identity and uses a directed Ctrl+C to verify the actual
  selected bytes before publishing the replacement again. This handles the
  Chromium fixture's shifted selection offsets around emoji without guessing.
  All writers verify the resulting complete text/caret. No writer is retried
  after dispatching an edit. A failed post-edit check tells the user to inspect
  the field; these application APIs do not offer atomic compare-and-swap.
- Unsupported Linux fields are left untouched and report that editable text is
  unavailable. There is no keystroke reconstruction or blind keyboard selection.

Linux queries current focus when each action arrives, independently of queued
window events. It waits for physical modifier release before forwarding a
shortcut and verifies the source is still focused. The shell/agent obtains its
actual draft when the request reaches the focused pane; AT-SPI retains and
revalidates the same input object. No typed-history sequence gates these routes.
Keyboard monitoring retains modifier state and resolves key names only for
explicit shortcut recording in Preferences. Mouse tracking and synthetic
backspace replacement have been removed from the Linux backend.

### Native input boundaries

Shell and AT-SPI frames are `decimal-cursor NUL UTF-8-text NUL`, capped at
32 KiB of text plus 32 framing bytes; correction targets/replacements are capped
at 8 KiB. UTF-8 boundaries are validated. Bash uses byte cursor positions and
Zsh/AT-SPI use character positions, converted by the native adapter. Text is
never interpolated into shell syntax or passed to the helper in arguments/environment.
The generated shell integration pins the executable's absolute path.

Shell stdin has a two-second total deadline, and an oversized streaming request
fails at the sentinel byte. AT-SPI probes have two-second deadlines; applying
has a six-second deadline to include the nested writer helper and confirmation,
with a two-minute maximum wait for review. The helper has a 512 MiB address-space
limit for third-party D-Bus allocations, limits traversal to 4096 retained nodes,
2048 children per node and 32 levels (also a 1.2-second traversal deadline),
and limits text reads to 8192 characters.
The tray and input clients share zbus's async-io backend. Enabling Tokio through
either dependency would start a CPU-sized worker pool in the input child and can
exhaust its address-space limit before connecting to D-Bus on larger machines.
The daemon kills/reaps abandoned helpers. Pipe output is explicitly flushed;
stdout contains only bounded frames and stderr is discarded by the daemon.

The Fcitx addon exposes one 120-second transaction bound to its originating
D-Bus connection. The Rust client authenticates the service's UID and pins its
unique bus owner. Replacements arrive as sealed memory descriptors, at most
4000 bytes, never unbounded strings or readable pipes in the input server.
Focus, capability, text, geometry and reset changes invalidate pending edits.
No key-event watcher or provider runs in the addon.

Clipboard paste uses a separate bounded helper, preserving at most 32 MIME
formats / 8 MiB in memory with a 1.2-second content-read deadline. A unique MIME
marker identifies its temporary offer. It restores only while that marker is
still present; a newer copy is retained. Parent EOF/timeout also attempts a
restore. Like wl-copy, a successful restore keeps an owner process until another
copy replaces it. Clipboard snapshots across different MIME offers cannot be
atomic; a format-set change cancels preparation. Selected-text readback is used
only to verify a range already determined from the live accessible field; it
never operates on terminal grids.

### Terminals

Shell integration and the shared TUI bridge correct old, pasted or
recalled input after navigation. Applications do not inherit Readline/ZLE
widgets; the agent launcher inserts a transparent PTY with a private editor
handoff. The daemon sends only Ctrl-Alt-F/G to supported terminal classes. The
currently focused pane routes that request, including when Herdr's persistent
server owns the actual child process. Word/sentence actions in terminals do not
fall back to keystroke reconstruction.

Explicit setup installs executable shims for the automatic TUI profiles in the
user data directory's `hyprcorrect/bin`. Bash/Zsh initialization prepends this
directory to PATH without duplicating entries and defines forwarding functions
only where no user alias or function already exists. Completion registrations
are preserved. Child processes, `env`, `command`, and multiplexer panes inherit
the executable shims; the functions also handle later PATH reordering by version
managers. Original binaries are not modified.

The CLI, installer and shell functions consume one versioned TOML catalog,
`crates/hyprcorrect-core/tui-profiles.toml`. Bounded user overrides/additions live
beside `config.toml` in `tui-profiles.toml`. Profiles describe command aliases,
sequential editor keys, editor environment variables and bounded handoff timing.
The PTY has no app-name branches. `input run --profile` accepts explicit binary
paths; one-off `--editor-key` options cover compatible unregistered TUIs.
Disabled or removed profiles make existing automatic shims pass through.
See [the TUI bridge contract](docs/tui-bridge.md) for schema and extension tests.

Automatic launch attaches whenever stdin/stdout are terminals, without parsing
agent arguments. Noninteractive descriptors or `HYPRCORRECT_DISABLE=1` execute
the checked original with unchanged arguments and descriptors, no socket and no
editor override. Executable resolution skips candidates whose canonical parent
is the shim directory, including symlinks back to those shims. A bounded header
read also skips generated shims inherited from other data directories, avoiding
recursive launch. PATH is bounded
to 32 Ki characters and 256 entries; the shim-directory path is bounded to 4096
characters. An original binary launched by absolute path, a separate PATH or
an agent already running cannot acquire the PTY retrospectively.

The PTY forwards bytes in 16 KiB output / 4 KiB input chunks, retaining only a
partial shortcut sequence. Shortcuts inside bracketed paste remain literal.
While correction is active, input stays in the terminal's bounded input queue.
The external editor uses an owner-only socket in a descriptor-pinned runtime
directory, authenticates same-UID peers and a random 128-bit session capability,
and exchanges metadata only (2 KiB/message, 0.5–2 second I/O deadlines).
Normal editor invocations pass through to the user's original editor while
disabling correction interception. Nested agent launches retain the original
editor rather than recursively invoking the parent bridge. Executables selected from PATH are opened,
validated and descriptor-pinned before launch; the helper uses the absolute
native executable and system Python with isolated imports. Each session exposes
its descriptor-pinned editor script as a single `/proc/.../editor` pathname,
avoiding app differences in parsing `$EDITOR` arguments and spaces. The native
executable is validated and descriptor-pinned for each correction or review,
so later operations pick up an installed update while an open transaction keeps
its original build. Daemon startup and shell installation refresh recognized
private launchers from older builds; `input refresh` also does this explicitly.
The compositor handoff targets a validated window address using separate
key down/up operations (`hl.dsp.send_key_state` on Lua configurations, the
legacy dispatcher on hyprlang). The Lua release is scheduled in the compositor
so it still runs if the daemon exits. This bypasses compositor shortcut matching
and avoids recursive triggers if Ctrl+Alt+F/G are bound globally. Terminal tags
also cover Omarchy's custom terminal/TUI app IDs. Herdr's Kitty keyboard press,
repeat and release encodings are handled explicitly; repeats/releases do not
request a second correction.
Multiplexers route these terminal bytes to the focused pane; no multiplexer
control API is used in production. The adapter's editor shortcut is injected
directly into its child PTY, past bindings such as Zellij's Ctrl+G lock mode.
The daemon publishes its PID only after installing its signal handlers and
finishing startup, so persistent compositor bindings cannot kill it with an
early SIGUSR1.

The native draft helper accepts a 40-byte ASCII marker seed with a two-second
stdin deadline. It opens a user-owned regular draft through secure_fs under a
512 KiB hard cap. Marker cleanup is committed and acknowledged before any
provider work (32 KiB text / 8 KiB correction bounds). Provider failure or a
45-second deadline therefore reloads the original clean draft. Missing or
duplicate markers and unsafe files fail without editing. An unacknowledged
handoff blocks submission until explicit editor recovery; request startup has
a configurable deadline (three seconds by default). Recovery recognizes the
complete editor-key sequence or a repeated correction shortcut, including
fragmented Kitty press/release events, and drops ordinary input/Enter. Recovery
removes a leftover marker without correction.
No draft copies or correction text are stored in the session directory; its
socket is removed on exit. SIGKILL can leave an inert directory until runtime
cleanup at logout/reboot.

Agent limitations are explicit: insert-mode text prompts only, the native app
places the caret at the end, and Codex trims trailing whitespace when reloading.
Kimi's and Pi's configured editors must allow per-launch environment overrides.
Other TUIs with the editor contract need only a profile; those without a draft
handoff need another explicit editing capability. Reading a terminal grid does not identify a
writable input range.

Review and LLM review use the same acquisition path as immediate correction.
The daemon forwards Ctrl+Alt+R/L to the focused terminal; Bash/Zsh widgets and
the agent PTY recognize both commands. `input correct --action` accepts word,
sentence, review and review-llm; the former `--boundary` spelling remains an
alias. Both review actions select the actual sentence range before the cursor.

The native input helper owns an in-memory review transaction and runs the
existing popup directly. Provider work and escalation exchange one bounded
request/result through capacity-one channels. The popup returns only an
explicitly accepted replacement to its owner. It never reads or writes the
daemon's global review file, sends a review-apply signal, or types into a
window. The shell validates its retained snapshot; the agent helper checks its
cleaned draft file identity before publishing. Cancel/close leaves the original
draft intact, including when a provider is still running. Other open reviews
cannot replace this transaction's state.

Each direct review has a 300-second UI deadline; the editor helper has 315
seconds and its PTY has 318 seconds after the editor connects. The marker is
still cleaned and acknowledged before opening the popup. Proposed text remains
within the 8 KiB target cap. The UI retains at most 256 suggestion sets, 16
alternatives per set and 256 bytes per suggestion string. Apply revalidates
the final edited replacement through `Target::replace`.

The desktop Escalate chord forwards Ctrl+Alt+L when a review popup is focused.
The popup chooses its owning transport: a direct transaction's worker channel,
or the legacy daemon review's separate `review-escalate` action. This avoids
routing the shortcut through an unrelated global review or feeding it back
into itself. At a terminal prompt the same chord starts an LLM review.

### Explicit shell setup

The repository's executable `setup` finishes Omarchy installation by invoking
`input install bash` on the installed native binary. It checks fixed install
locations, validates owner/type/mode on an open executable descriptor, and execs
that descriptor. Executable aliases can be symlinks; profile files cannot.
There is no setup side effect during QML loading or plugin enabling.

Linux agent shims are installed explicitly before the profile block. Their
directory and files are owner-only (0700); reads and generated scripts are capped
at 32 KiB. Existing files must have the generated header, safe ownership, modes
and type. Writes use `secure_fs` with checked file identity; unmanaged files and
symlinks are refused. Executable and directory paths are quoted using the same
bounded, control-character-rejecting routine as profile setup, and a PATH
separator in the directory is refused. Removing one shell's profile block leaves
the shared launchers available to other configured shells.

Profile setup reads at most 256 KiB through `secure_fs`, retains that limit after
adding its block, backs up the original under a unique sibling name with mode
0600, and publishes against the observed file identity. It preserves the
profile's original permissions and all bytes outside its marked block, including
a missing final newline or non-UTF8 comments. Duplicate or incomplete markers
are refused. Repeated installation is a no-op; moving the native binary updates
the same block. Removal affects only the managed block. The source command quotes
an absolute executable path, rejects control/bidi characters and skips loading
when the executable is absent. A failed publication leaves the original backup
available. Existing terminals pick up the change only after starting a new shell
or explicitly sourcing their profile.

## Architecture

A 4-crate workspace, modeled on `vernier`:

```
hyprcorrect/
  Cargo.toml                  # workspace
  crates/
    hyprcorrect-core/         # config, keystroke buffer, replacement
                              #   planning, CorrectionProvider trait +
                              #   spellbook / LLM / LanguageTool impls
    hyprcorrect-platform/     # per-OS capture, synthetic input, hotkeys,
                              #   frontmost-app, tray
                              #   (src/linux/ src/macos/ src/windows/)
    hyprcorrect-ui/           # egui preferences window + suggestion popup
    hyprcorrect/              # the binary / daemon (package & binary: hyprcorrect)
```

Runtime model (like `vernier`): one binary running as a background
daemon — a tray item on Linux (`ksni`), a menu-bar item on macOS
(`NSStatusItem`). The egui preferences window opens on demand; the
suggestion popup appears on the hotkey. Subcommands
(`hyprcorrect`, `hyprcorrect --prefs`, `hyprcorrect fix-word`, …) rather
than `mousehop`'s separate-GUI + IPC split.

On Omarchy, an optional Quickshell bar widget connects through a private
`0600` Unix socket and receives bounded, plain-text-safe JSON snapshots. The
live connection is also the ownership signal for the icon: at least one widget
connection makes the `ksni` item `Passive`; the last disconnect makes it
`Active` again. Widget actions use fixed `hyprcorrect shell` subcommands for
pause, provider routing, and Vim review mode. Secrets and complex preferences
never cross this bridge.

## Platform layer

Each capability sits behind a common trait in `hyprcorrect-platform`,
with a per-OS backend:

| Capability | Linux / Wayland | macOS | Windows (stub) |
|---|---|---|---|
| Keyboard monitoring | `evdev` modifiers + `xkbcommon` for explicit shortcut recording | `CGEventTap` (listen) | `WH_KEYBOARD_LL` |
| Text replacement | Shell/agent drafts; AT-SPI-verified Fcitx, range edits or selection/paste | `CGEvent` + unicode string | `SendInput` |
| Global hotkey | Hyprland `hyprctl eval` + `hl.bind` for Lua configs, `hyprctl keyword bind` for legacy configs, then `SIGUSR1`; `ashpd` GlobalShortcuts portal once compositor auto-bind matures | `RegisterEventHotKey` (Carbon) | `RegisterHotKey` |
| Focused app | Hyprland IPC (`activewindow`) | `NSWorkspace.frontmostApplication` | `GetForegroundWindow` |
| Tray / menu bar | `ksni` | `NSStatusItem` | — |

Notes:

- **Linux keyboard monitoring** reads evdev without grabbing devices. It needs
  read access to `/dev/input` to wait for modifier release and record shortcuts.
  It does not translate ordinary key presses into text or retain typing history.
- **Linux replacement** uses editor-owned drafts or an accessible input object.
  The compositor forwards a fixed Ctrl+Alt action chord to the focused terminal
  pane. No text is typed or deleted through `wtype`.
- **Hotkeys:** on Hyprland today the daemon adds an inline `hl.bind`
  through `hyprctl eval` (or `hyprctl keyword bind` on legacy configs)
  whose `exec` raises `SIGUSR1` on itself —
  Hyprland intercepts the chord so terminals never see it, and the
  daemon manages its own keybind (no `hyprland.conf` edit required).
  The `ashpd` GlobalShortcuts portal is the planned cross-compositor
  route; `xdg-desktop-portal-hyprland` 1.3 doesn't yet honor
  `preferred_trigger`, so we'll revisit it together with other
  compositors. The GUI's hotkey picker writes whichever mechanism is
  active.
- **macOS** uses the OS-provided unicode for both capture
  (`CGEventKeyboardGetUnicodeString`) and typing
  (`CGEventKeyboardSetUnicodeString`), so no manual keymap handling.
  Needs Accessibility + Input Monitoring (TCC); the daemon
  detects/prompts (`mousehop`'s TCC probe/watch are the pattern).
- All backends use **permissively-licensed crates only** (`evdev`,
  `xkbcommon`, `wayland-client`, `signal-hook`, `ksni`, `ashpd`,
  `objc2-*`, `windows`, `enigo`). No lan-mouse/GPL-derived code —
  hyprcorrect is MIT/Apache like `vernier`.

### Platform interface — M2 macOS surface

The original M2 interface below describes the legacy macOS capture/emit path.
Linux now uses `capture::start(chord_capture)` for modifier state and recording,
and `emit::request_input_action(action, address)` for directed editor requests.
Shared provider and configuration code remains in the daemon.

```rust
// capture
pub fn start(chord: &core::Chord) -> Result<Receiver<core::Key>, CaptureError>;

// emit
pub fn replace(backspaces: usize, insert: &str) -> Result<(), EmitError>;

// hotkey
pub fn install_bind(chord: &core::Chord)   -> Result<(), HotkeyError>;
pub fn uninstall_bind(chord: &core::Chord) -> Result<(), HotkeyError>;
pub fn signal_channel()                    -> Result<Receiver<HotkeyEvent>, HotkeyError>;
// HotkeyEvent::{Trigger, Reload, Release, Shutdown}.

// focus
pub struct InitialFocus { pub address: String, pub class: String }
pub enum FocusEvent { Focused { address, class }, Closed { address } }
pub fn start() -> Result<(Option<InitialFocus>, Receiver<FocusEvent>), FocusError>;

// tray
pub fn start(paused: Arc<AtomicBool>)
    -> Result<(TrayHandle, Receiver<TrayEvent>), TrayError>;
// TrayHandle::refresh() — re-publishes properties; called after pause toggle.
// TrayEvent::{TogglePause, OpenPrefs, Quit}.
```

The `Chord` type (`core::Chord`) is the parsed accelerator —
modifier flags + uppercase key name. `Chord::hyprland_modifiers()` /
`hyprland_key()` produce the Linux bind syntax; the macOS hotkey
backend uses the same struct to translate to `RegisterEventHotKey`
parameters.

**Signal contract** (Unix-portable, shared by both backends):

| Signal | Sender | `HotkeyEvent`  | Daemon action |
|---|---|---|---|
| `SIGUSR1` | hyprctl bind / Carbon callback | `Trigger`  | Run `fix-last-word` against the active window's buffer. |
| `SIGUSR2` | prefs subprocess | `Release`  | `uninstall_bind(&chord)`; keep running so the prefs window can capture the chord's key press. `Reload` re-installs. |
| `SIGHUP`  | prefs subprocess after Save / Cancel | `Reload`   | Re-read `config.toml`; `install_bind(&chord)` (idempotent — also covers post-`Release`). |
| `SIGTERM` / `SIGINT` | user, systemd, pkill | `Shutdown` | Run cleanup: `uninstall_bind`, drop tray handle, `runtime::clear_pid`, exit loop. |

**Runtime PID file** (`core::runtime`): the daemon writes its PID to
`$XDG_RUNTIME_DIR/hyprcorrect.pid` (or `$TMPDIR/...` on macOS) at
startup and removes it on clean shutdown. Both the hyprctl bind's
`exec` (`kill -USR1 $(cat …)`) and the prefs subprocess's
`signal_daemon` lookup read from this file. Targeting by PID avoids
the `pkill -x hyprcorrect` trap where the prefs subprocess shares
the daemon's binary name and would receive the signal too.

**Prefs subprocess singleton.** `acquire_singleton` binds
`UnixListener` at `$XDG_RUNTIME_DIR/hyprcorrect-prefs.sock`. If
already bound, the new invocation best-effort tells the desktop to
focus the existing window and exits. The cfg-gated focus call is
`hyprctl dispatch focuswindow class:hyprcorrect-prefs` on Linux;
macOS M2 adds a sibling branch via `NSRunningApplication.activate`
or `osascript -e 'tell app "hyprcorrect-prefs" to activate'`.

**UI / chord chip** uses a `shortcut` egui font family chained as
`[symbol-sans, egui-defaults, omarchy.ttf]` (Omarchy last so its
partial-coverage cmap doesn't eat letters). The chip's display goes
through `chord_glyphs()` which maps `SUPER → \u{e900}` (or `⌘`
fallback) / `CTRL → ⌃` / `SHIFT → ⇧` / `ALT → ⌥` plus named-key
glyphs (`SPACE → ␣`, `RETURN → ↵`, arrows, …). Storage in
`config.hotkeys` stays as plain `+`-separated UPPERCASE strings.

**Privacy app-picker.** `linux::list_running_classes` shells out to
`hyprctl clients -j` to populate the prefs ComboBox; macOS M2's
equivalent should enumerate `NSWorkspace.runningApplications` and
return bundle identifiers (so the blocklist on macOS is a list of
`com.apple.Safari`-style strings rather than X11/Wayland classes).
The app-picker UI itself is platform-independent egui.

macOS-specific extras M2 will need on top of the shared interface:

- **TCC permission flow.** Capture (`CGEventTap`) needs Input
  Monitoring; emit + hotkey may need Accessibility. The daemon probes
  on startup and surfaces the system prompts (mirror `mousehop`'s TCC
  probe/watch).
- **Trigger under Carbon.** `RegisterEventHotKey` registers a global
  chord and the Carbon runloop dispatches it. The simplest wiring is
  for the macOS hotkey callback to `raise(SIGUSR1)` on the current
  process, so `signal_channel` can stay the same shape — the
  `Trigger` branch fires on SIGUSR1 either way. `SIGUSR2` (`Release`)
  on macOS just means "stop dispatching the Carbon hotkey to the
  app" until the next `Reload`; the simplest form is to call
  `UnregisterEventHotKey` and re-register on Reload, mirroring the
  Linux `uninstall_bind` / `install_bind` pair.
- **Per-window focus.** macOS's `NSWorkspace.frontmostApplication`
  gives app-level focus, not window-level. App-level addressing
  (bundle identifier as `address`) is acceptable for M2; per-window
  buffers degrade to per-app buffers, which is still a strict
  improvement over the M1 "single global buffer" the Linux side had.

## Legacy macOS text tracking

The Linux daemon has no typing-history fallback. The separate macOS backend
still uses a bounded rolling buffer for its synthetic-input implementation. Navigation is not modeled
as an exact cursor position: arrows, Home/End and word jumps invalidate it.
Clicks travel through the same sequenced channel as keys, so further typing
starts a fresh suffix. Held repeats invalidate instead of estimating how many
characters the compositor delivered. Enter, Tab, Escape, vertical navigation,
Delete and Insert reset regardless of legacy reset-key settings.

Changing focus clears the destination buffer, except the return from a closing
review that requested apply; its source revision is checked before emission. Pause/resume clears
all remembered text. A correction never searches another word and never sends
End to establish a guessed line boundary. Counted deletion is restricted to
ASCII input, with existing emoji-marker preservation retained for review.

Synthetic input remains a best-effort fallback: it cannot make an arbitrary
application's editing operations atomic, and application changes not represented
by captured keys may be unknowable. Direct adapters are the route to correcting
existing text after navigation.

## Correction providers

A pluggable trait in `hyprcorrect-core`:

```rust
#[async_trait]
trait CorrectionProvider {
    /// `text` is the buffer slice to correct; `ctx` carries the
    /// focused-app id and the user's locale.
    async fn check(&self, text: &str, ctx: &Context) -> Result<Vec<Correction>>;
}

struct Correction {
    span: Range<usize>,         // byte range within `text`
    original: String,
    suggestions: Vec<String>,   // best-first
}
```

Shipped implementations:

| Provider | Locality | Use | Notes |
|---|---|---|---|
| **spellbook** | in-process, offline | bundled default | Pure-Rust, Hunspell-compatible — one dependency. Spell-check + suggestions over the standard en_US dictionary; instant, English. |
| **LLM** (Claude/OpenAI/…) | network | contextual + sentence | Best at ambiguous cases (`vernuer` → `veneer` vs `vernier`) and whole-sentence fixes; needs an API key; ~1s latency. Reference impl: Anthropic, a fast model (e.g. Haiku) with prompt caching. Preferences stores **up to 5 hosted providers** as tabs (one per backend), each with its own model and OS-keychain key (`llm.<backend>`); the **active** provider is the first in the list (an *Active* checkbox move-to-front reorders, MRU-style) and is the one `ProviderId::Llm` uses. The Backend/Model fields are editable combo boxes (pick a suggestion or type your own). Three request shapes cover every backend: **Anthropic** Messages, **OpenAI-compatible** Chat Completions (`openai`, `openrouter`, `mistral`, `groq`, `deepseek`, `xai`, and a custom `openai-compatible` endpoint — one code path, different base URLs), and **Gemini** `generateContent`. The `openai-compatible` backend takes a user-supplied **Base URL** (persisted in `config.toml`) so it can target a local Ollama / LM Studio / vLLM server or any other OpenAI-style API; its API key is optional (local servers need none). An unrecognized typed-in backend is the only thing that still falls back to the offline provider — the UI flags that inline. |
| **LanguageTool** (HTTP) | network (self-host) | optional | POSTs to a configurable `/v2/check` URL with `level=picky`. Off until a URL is set — for when you run your own server. No bundled Java. Preferences offers an optional one-click *Install with Docker* convenience that pulls `erikvl87/languagetool` and runs it on the configured port; the provider itself remains URL-only and works against any LanguageTool server. Real-word confusions (`wear`/`where`) need the server's optional **n-gram** dataset (~8.4 GB), tracked separately from the container: a Preferences *Download n-grams* button streams + unzips it to the app data dir (progress + cancel) and recreates the container with it mounted (`langtool_languageModel`), or a folder field accepts data you already have. The chosen folder is persisted to `config.toml` (`ngram_dir`) when enabled, and — since the recreated container outlives the prefs — recovered from the container's `/ngrams` mount if the config ever loses it, so the UI doesn't forget a path the server is still serving. Without n-grams those confusions are missed by design (the LLM-escalation button is the alternative). |

**Routing:** "fix last word" → spellbook (instant, local). "fix last
sentence" / "show options" → the configured smart provider (LLM if a key
is set, else spellbook). Offline-first-then-LLM-on-demand is a config
option. **Fallback chain:** when a path routed to the LLM can't run — no
key, an unwired/typed-in backend, or the call fails — the daemon prefers
a configured LanguageTool server over the offline spellbook, gated by the
**Behavior → "Try LanguageTool before Spellbook"** toggle
(`behavior.fallback_to_languagetool`, on by default). With the toggle off,
or LanguageTool disabled, an LLM miss drops straight to spellbook. This
applies to every path (fix-word, fix-sentence, review). This offline+LLM
split is deliberate: spellbook kills obvious
typos with zero latency and zero network; the LLM handles genuinely
ambiguous corrections that need context — the cases the Google-search
prototype was really being used for.

## Interaction modes

Actions are a list of bindable commands in config; each can be bound to a
hotkey:

- `fix-last-word` — quick, no UI. Apply the top suggestion in place.
  (The single-key flow from the macOS prototype.)
- `fix-last-sentence` — quick, no UI.
- `review` — open the popup for the last word / N words / sentence.

The **review popup** (egui) opens with the proposed correction shown as
editable text. Before mapping on Hyprland, it registers its floating/centered
placement through the active Lua or legacy config interface. A stable named
Lua rule prevents duplicates; registration on every launch also covers direct
shell reviews and compositor config reloads without a daemon restart. The
fixed compositor calls each have a three-second deadline and 64 KiB bounds
on stdout/stderr, and validate the response text as well as the exit status.
The popup has two modes that `Ctrl+E` toggles between. It
opens in word-edit by default, or straight into vim when
`behavior.review_starts_in_vim` is set (in which case `Ctrl+E` flips to
word-edit); switching from vim re-diffs the edited sentence so vim edits
carry into the word fields:

- **Word-edit mode**: the words the corrector *changed* render
  as inline single-line fields; unchanged words stay static. The first
  changed word opens focused with its text selected, so typing replaces
  it. `Tab`/`Shift+Tab` and `←`/`→` move between fields, `Enter` applies,
  `Esc` cancels. A word-level LCS diff of original vs corrected decides
  which words are editable (`hyprcorrect-ui/src/worddiff.rs`).
  The original sentence is shown above the proposed one in monospace,
  **column-aligned** so each correction sits directly under the word it
  replaces — the same LCS pairing assigns both rows to a shared column
  grid, padding words and leaving a blank gap on whichever row inserted
  or deleted a word (`worddiff::align`). A word's trailing punctuation is
  folded into its column width (a corrected `well,` shares a column with
  `well`), so added/removed punctuation can't shove later columns
  sideways; only whitespace separates columns. Misspellings carry a red
  squiggle, corrections a blue one. Each focused field shows a ranked
  **suggestion list** inline below (number keys or `↑`/`↓`+`Enter`;
  picking one advances to the next correction, or applies on the last).
  The popup grows with the sentence up to **half the monitor width**
  (the daemon passes the focused monitor's logical width); longer
  sentences wrap, with both rows broken at identical columns and ~1.5
  line-height between wrapped lines. Column widths track each field's
  *current* length, so a field grown by typing re-wraps with the rest of
  the line instead of running off the edge.
- **Vim mode**: the whole sentence becomes a small modal
  editor — a deliberate *subset* of vim, for when the correction is
  wrong and needs free-form fixing. NORMAL/INSERT/COMMAND; motions
  `h l w b e 0 ^ $ j k` / `gg` / `G` / Home / End (with `virtualedit`-style
  column-keeping `j`/`k` and end-of-line access); edits
  `x r s S D C dd cc`; operators `d`/`c` over those motions and the
  `iw`/`aw` text objects (so `ciw`, `dw`, `daw`, with vim's `cw`==`ce`);
  leading counts; undo `u`, redo `Ctrl+R`, and repeat `.`. `z=` over a
  word opens the same ranked spell-suggest dropdown as word-edit mode
  (`1`–`5` / `j`/`k` / arrows + `Enter` choose; picking advances to the
  next word with suggestions, or applies on the last). `:w`/`:wq`/`:x`
  and normal-mode `Enter` apply; `:q`/`:q!` *and `Esc` in NORMAL* cancel;
  `Esc` in INSERT returns to NORMAL; INSERT `Enter` inserts a newline. The
  Original is shown column-aligned above the editor on the
  same grid as word-edit mode (the buffer's *display* is space-padded to
  the columns while the vim cursor/motions keep working on the raw text,
  via a raw→display index map). It is a self-contained Rust state machine
  (`hyprcorrect-ui/src/vimedit.rs`), **not** real nvim — chosen to stay
  in-window, dependency-free, and identical on macOS.
  **Out of scope (v1):** registers/yank/paste, visual mode, marks, search,
  ex ranges, and `.`/counts composition beyond a single recorded change.

**Escalate to the LLM.** When the smart provider (LanguageTool/spellbook)
gets it wrong, an *"Ask LLM"* button — and a configurable chord (default
`Super+Ctrl+Alt+Shift+L`) — re-run the *original* sentence through the LLM
and reload the popup with its correction + suggestions. The button is
always shown (progressive discovery); with no LLM key configured it opens
Preferences → Providers so the user can add one. The daemon builds the LLM
provider whenever a key exists (not only when it's the smart/default
provider), so on-demand escalation works while keeping routine fixes
offline. Mechanically: the popup/chord writes a `review-llm` action and
signals; the daemon re-corrects and rewrites the request file with
`pending` toggled, which the popup notices (it polls the file while idle)
and reloads.

On apply the popup writes the (possibly edited) sentence back into the
review-request file and signals the daemon, which performs the emit.
Newlines in a correction are emitted as Shift+Enter (not a bare Return)
so a multi-line edit inserts line breaks rather than submitting
chat-style inputs like the Claude Code prompt. On Wayland it is an egui
window plus a shipped Hyprland window rule
(float/pin/focus) for MVP; a real `wlr-layer-shell` surface is a later
upgrade. On macOS it is a borderless `NSPanel`.

## Configuration & GUI

- `config.toml` under the platform config directory, resolved by the
  `directories` crate (`~/.config/hyprcorrect/` on Linux); `toml` + `serde`.
- Secrets (LLM API keys) go in the OS keychain via the `keyring` crate
  (persistent Secret Service on Linux, macOS Keychain, Windows Credential
  Manager), never in `config.toml`. Linux explicitly selects Secret Service;
  the kernel backend is retained only to migrate still-available older keys.
  Saves verify readback, and Preferences keeps read errors visible.
- egui preferences window (`hyprcorrect-ui`, pattern from
  `vernier-ui/prefs.rs`), panels: Hotkeys, Providers, Behavior
  (inter-key delay, reset sensitivity), Privacy (app blocklist, password
  handling), About. It opens **tiled** (no float rule) and is freely
  resizable — we deliberately do **not** cap its floating width. That was
  tried and abandoned: no clean lever exists on Hyprland. A Wayland
  `max_size` set via `ViewportBuilder` force-floats the window (breaks
  tiling); a client self-resize (`ViewportCommand::InnerSize`) is ignored
  for a mapped window; the `maxsize` *windowrule* is open-time only (doesn't
  clamp a live drag); a `resizewindowpixel` snap overshoots then animates
  back; and a *runtime* `MaxInnerSize` does hard-clamp the width but then
  blocks un-floating and makes the window jump to its forced size on move.
  Not worth the trade-offs — let it be whatever size.

```toml
# config.toml sketch
[hotkeys]
fix-last-word = "..."          # hyprctl chord / Carbon binding descriptor
review        = "..."

[providers]
default = "spellbook"
smart   = "llm"                # used by fix-last-sentence / review

# Up to 5 LLM providers, one per backend. The FIRST entry is the active
# one (ProviderId::Llm uses it). Each key lives in the OS keychain at
# `llm.<backend>`, never here.
[[providers.llms]]
backend = "anthropic"
model   = "claude-haiku-4-5"

[[providers.llms]]
backend = "openai"
model   = "gpt-4o-mini"

# A local / custom OpenAI-compatible endpoint (Ollama, LM Studio, …).
# `base_url` is required for this backend; the key is optional.
[[providers.llms]]
backend  = "openai-compatible"
model    = "llama3.1"
base_url = "http://localhost:11434/v1"

[providers.languagetool]
enabled  = false
url      = "http://localhost:8081"
# ngram_dir = "/path/to/ngrams"  # set once n-grams are enabled; recovered
                                 # from the running container if ever lost

[behavior]
pause_per_backspace_ms   = 8
fallback_to_languagetool = true   # LLM miss → LanguageTool before Spellbook
definitions              = "local"  # off | local (bundled WordNet) | online

[privacy]
app_blocklist = ["1password", "keepassxc"]
```

**Word definitions.** The review popup's suggestion dropdown shows the
definition of the highlighted option (or the applied word) first, on a
line labeled "Definition:" above the options, updating as you move
between options. Source is `behavior.definitions`: `local`
(default) reads a bundled, gzipped WordNet 3.1 gloss set
(`hyprcorrect-core/assets/definitions-en.tsv.gz`, ~83k single-word
lemmas, lazily decompressed + looked up in-process) — fully offline;
`online` queries `api.dictionaryapi.dev` on a worker thread (cached,
non-blocking) and sends the looked-up word to a third party; `off`
hides the line. Words WordNet doesn't cover (proper nouns, most function
words, misspellings) show *no definition*. WordNet's permissive license
is reproduced in `assets/WORDNET-LICENSE.txt`.

## Security & privacy

hyprcorrect is, mechanically, a global key listener. It is designed
defensively:

- The buffer is in-memory only, bounded, never written to disk, and
  never logged (text is redacted even at debug level).
- **Password / secure fields:** buffering is suppressed. macOS exposes
  secure-input state (`IsSecureEventInputEnabled`) and the tap stops
  receiving keys there anyway; on Wayland, where field roles are not
  reliably exposed, suppression leans on an app blocklist and a manual
  pause.
- A visible **pause control** (tray menu + a hotkey) and a tray
  indicator showing whether desktop correction shortcuts are paused.
- Typed text leaves the machine only when a network provider (LLM,
  remote LanguageTool) is the active backend, and only the snippet being
  corrected. The spellbook default keeps everything local. The GUI states
  this plainly per provider.

## Licensing

MIT OR Apache-2.0, matching `vernier`. Only permissively-licensed
dependencies; no code derived from lan-mouse/`mousehop` (GPL). The
synthetic-input layer is written fresh against the relevant OS APIs and
Wayland protocols.

## Phased build plan

| Milestone | Deliverable |
|---|---|
| **M0 — Scaffold** | `git init`; 4-crate workspace, edition 2024, shared deps, `rust-toolchain.toml`, dual license, CI + `release-plz` skeleton. Mirrors `vernier`. |
| **M1 — Linux quick-fix slice** | `evdev` capture + xkb mapping → per-window buffers driven by Hyprland focus events; offline spell-check provider (spellbook); `wtype`-based synthetic input; one hyprctl-bound hotkey signaling `SIGUSR1`; ksni tray; `fix-last-word` working end-to-end on Hyprland incl. terminals. No GUI. Proves the riskiest path. |
| **M2 — macOS parity** | `CGEventTap` capture, `CGEvent` emulation, Carbon hotkey, TCC permission flow. `fix-last-word` on macOS. Core now runs on both. |
| **M3 — Config GUI + tray** | egui prefs (Hotkeys / Providers / Behavior / Privacy / About) running standalone via `hyprcorrect prefs`; `config.toml` with serde defaults; `keyring`-backed LLM API key storage; ksni tray expanded with Pause/Resume + Open Preferences + Quit, live status refresh; pause control gates the daemon; `SIGHUP` config reload with safe trigger rebind; daemon PID file for targeted reload. (Linux landed first; the macOS side is a `NSStatusItem` tray + a cfg-gated focus call — the UI itself is platform-independent.) |
| **M4 — Review popup + sentence mode** | egui popup with two edit modes — inline word-field editing and a `Ctrl+E` in-app vim subset — that writes the edited sentence back to the daemon for emit; `fix-last-sentence`; LLM provider wired in. |
| **M5 — Selection fallback + polish** | Clipboard/selection secondary mode; per-app behavior; inter-key delay tuning; LanguageTool-HTTP provider; IME caveats handled. |
| **M6 — Packaging** | AUR (source/-bin/-git like `vernier`), macOS dmg (ad-hoc signed), GitHub releases via `release-plz`. Windows remains a stub. |

Riskiest-first: M1 proves the capture → correct → replace engine on the
hardest platform before any UI exists.

## Open questions / risks

- `evdev` requires `input`-group membership on Linux — onboarding
  friction; setup must detect and guide.
- `enigo`'s Wayland emulation may be insufficient → fall back to the
  hand-rolled `virtual-keyboard-v1` impl.
- Fast synthetic typing can drop characters in some apps → configurable
  inter-key delay; may need per-app tuning.
- IME / dead keys / non-Latin layouts in the buffer — degraded; needs
  design before non-English support.
- Frontmost-app detection is compositor-specific on Wayland; solid on
  Hyprland via its IPC, best-effort elsewhere.
- Popup focus/placement on Wayland without layer-shell relies on a
  Hyprland window rule for MVP.
