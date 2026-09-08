# TUI bridge profiles

Hyprcorrect can correct any local terminal editor that implements this contract:

1. Bracketed paste inserts text at the actual caret in its editable draft.
2. A keyboard shortcut exports that draft to a UTF-8 file and launches an
   external editor selected through an environment variable.
3. The app waits for the editor to exit successfully, then reloads the file
   into the draft without submitting it.

All compatible apps use one PTY bridge and the same word, sentence, Review and
Escalate code. It marks the caret only when correction is requested. It never
reconstructs the draft from keystrokes or terminal output. An app that lacks
this contract needs another way to expose its editable buffer; a profile cannot
make a terminal's rendered grid into an editor API.

## Built-in profiles

| Profile | Command | Default editor handoff | Editor environment, in priority order |
|---|---|---|---|
| `codex` | `codex` | Ctrl+G | `VISUAL`, `EDITOR` |
| `claude` | `claude` | Ctrl+G | `VISUAL`, `EDITOR` |
| `kimi` | `kimi` | Ctrl+G | `VISUAL`, `EDITOR` |
| `kimi-cli` | `kimi` | Ctrl+O | `VISUAL`, `EDITOR` |
| `opencode` | `opencode` | Ctrl+X, then E | `VISUAL`, `EDITOR` |
| `pi` | `pi` | Ctrl+G | `VISUAL`, `EDITOR` |
| `crush` | `crush` | Ctrl+O | `EDITOR` |

Setup installs automatic launchers for all listed commands. `kimi-cli` is an
explicit profile because two Kimi versions share the executable name `kimi`.
The launchers contain no application-specific logic and do not install the TUIs.

The catalog follows upstream editor contracts:
[Codex](https://github.com/openai/codex/blob/rust-v0.153.1/codex-rs/tui/src/external_editor.rs),
[Claude Code](https://code.claude.com/docs/en/interactive-mode),
[Kimi](https://moonshotai.github.io/kimi-code/en/reference/keyboard.html),
[older Kimi](https://moonshotai.github.io/kimi-cli/en/reference/keyboard.html),
[OpenCode shortcuts](https://opencode.ai/docs/keybinds/) and
[editor implementation](https://github.com/anomalyco/opencode/blob/dev/packages/tui/src/editor.ts),
[Pi](https://github.com/badlogic/pi-mono/tree/main/packages/coding-agent),
[Crush shortcuts](https://github.com/charmbracelet/crush/blob/main/internal/ui/model/keys.go) and
[editor implementation](https://github.com/charmbracelet/crush/blob/main/internal/ui/model/ui.go).
Automated fixtures exercise every built-in contract. Real-app regression tests
also cover installed Codex and Claude Code; OpenCode, Pi, Crush and Kimi have
not yet been verified against installed releases in this change.

Use the app's standard input mode with its prompt focused. Customized shortcuts
must also be reflected in its Hyprcorrect profile. An app-level editor setting
can take priority over environment variables: clear Kimi's `[editor].command`
(older CLI: `default_editor`) or Pi's `externalEditor` setting to use this
handoff. Hyprcorrect does not rewrite application settings.

The app controls where the caret lands after reload, commonly the end of the
draft. Apps may also trim outer whitespace (Codex and Crush do). Text outside
the correction range is preserved by Hyprcorrect, subject to the app's reload
behavior. Approval dialogs, pickers, terminal scrollback, remote machines and
apps whose sandbox cannot access the local editor/socket are outside this
contract.

## Launching

After `hyprcorrect input install bash` (or `zsh`), source the integration or open
a new shell. Normal supported commands use the bridge. The same PATH works in
Herdr, tmux, cmux and Zellij panes without separate multiplexer adapters.
The pane must pass the correction shortcut to the child. No running process
can acquire the bridge retroactively.

```sh
hyprcorrect input profiles             # available profiles and override path
hyprcorrect input profiles --json      # effective, validated catalog
hyprcorrect input run -- codex resume
hyprcorrect input run --profile codex -- /opt/codex/bin/codex resume
hyprcorrect input run --profile kimi-cli -- kimi

# A compatible TUI that is not in the catalog, without editing any config:
hyprcorrect input run --editor-key ctrl+x --editor-key e -- example-tui --flag
```

The interactive shell also defines `htui` as shorthand for `hyprcorrect input
run`. The older `input agent PROFILE -- ...`, `hcodex`, `hclaude` and `hkimi`
commands remain available. An unknown program requires an explicit profile or
editor shortcut; Hyprcorrect does not guess one and inject it.

Arguments pass through to the original program. `input run` bypasses the bridge
when stdin or stdout is redirected, or when `HYPRCORRECT_DISABLE=1` is set.
Automatic launchers resolve the real executable past Hyprcorrect's launchers,
including launchers inherited from a different data directory. Original
executables, aliases, functions and completions are preserved. An original
binary started by absolute path bypasses automatic launchers; use `input run
--profile` for that case.

## Add or override a profile

Create `~/.config/hyprcorrect/tui-profiles.toml`, or use the location printed by
`input profiles` when `XDG_CONFIG_HOME` is set:

```toml
version = 1

[[profiles]]
name = "example"
commands = ["example-tui", "example-alias"]
editor_keys = ["ctrl+x", "e"]
editor_env = ["EXAMPLE_EDITOR", "VISUAL", "EDITOR"]

# Override only specified fields of an existing profile.
[[profiles]]
name = "opencode"
editor_keys = ["ctrl+y"]

# Keep a profile for explicit launches, without automatic interception.
[[profiles]]
name = "pi"
automatic = false
```

Run `hyprcorrect input profiles` to validate the file. Run `hyprcorrect input
install bash` again when adding command names; it installs their PATH launchers.
Source the integration again or open a new shell to add forwarding functions.
Changing keys or disabling/removing a profile takes effect on the next command
launch. Existing automatic launchers become pass-through commands when their
profile is disabled or removed, so stale launchers do not break the underlying
program. A malformed profile file produces an error before launching or touching
a draft; `HYPRCORRECT_DISABLE=1` bypasses profile loading through `input run`.

Profiles with the same name merge field by field with the built-in profile.
New profiles require `commands` and `editor_keys`. All other defaults are:

```toml
editor_env = ["VISUAL", "EDITOR"]
automatic = true
paste_delay_ms = 80
key_delay_ms = 60
handoff_timeout_ms = 3000
```

`editor_keys` is a sequence of 1–4 keys, not a list of alternative bindings.
Supported keys are Ctrl+letter, Alt+letter, Alt+Ctrl+letter, F1–F12 and single
letters/digits; uppercase suffix letters retain their case. Submission, EOF
and interrupt keys (Enter, Ctrl+J/M/D/C) are rejected. There are no shell
snippets, arbitrary escape sequences or macros that submit commands.

Each profile accepts 1–8 distinct command names and 1–4 editor variables
(`VISUAL`, `EDITOR`, or an `APP_EDITOR` name). Names are bounded ASCII
identifiers; shell-reserved names are rejected. Only one automatic profile may
claim a command. The file is limited to 64 KiB, 64 merged profiles and 128
automatic commands, and is read once through an owned, checked file descriptor.
Unknown fields, symlinks, FIFOs and unsafe files are rejected. Timing bounds
are 20–1000 ms for paste, 10–500 ms between keys and 500–10000 ms for handoff.

## Handoff and recovery

The bridge places a random invisible marker at the live caret, waits briefly
for the paste to settle, then sends the configured editor keys inside the
child's PTY. The temporary editor is one executable `/proc/.../editor` path,
so applications that split `$EDITOR` on spaces or treat it as a filename both
work. Its pathname stays pinned for the session. Each invocation validates and
opens the installed native executable, then holds that exact build until the
review/correction completes. The next invocation can use an updated build;
an open transaction cannot switch versions halfway through. If the installation
is removed, the original session executable remains available as a fallback.
An unsafe replacement is rejected rather than silently using an older build.
Daemon startup, shell installation, or `hyprcorrect input refresh` migrates
recognized private launchers from older versions without restarting the TUIs.
Launchers for other installations and customized scripts are left alone.
The original editor still opens when the user invokes the app's editor shortcut
normally.

The editor authenticates to a private socket, and the native helper opens the
actual draft through checked, bounded file I/O. It removes the marker before
calling the provider, corrects the requested range, and acknowledges cleanup.
Review and Escalate use this same path. Normal input waits during correction.

If the app fails to hand over its draft, submission is blocked. Press the
correction shortcut again or the app's complete editor shortcut to retry
cleanup; this recovery restores the original draft without applying a fix.
Recovery recognizes fragmented sequences and Kitty keyboard events, ignores
keys inside bracketed paste, and discards queued ordinary input and Enter.
Ctrl+C remains available. A wrong app mode or an overridden editor setting
must be resolved before the app can provide a clean draft.

## Contributing built-in support

Add a profile to `crates/hyprcorrect-core/tui-profiles.toml`, with a primary
source for the editor contract. The CLI, installer and shell functions all
consume this catalog; no app-name branches belong in the PTY bridge.

Add an independent contract fixture in `scripts/test-agent-integration.py`.
Its assertion checks that every built-in profile has coverage. Verify cursor
navigation, Unicode, text after the caret, manual editor use and recovery.
Test against the real app in a disposable home when available; never submit a
prompt or use personal provider credentials for these tests.

```sh
cargo test --workspace --all-features --locked
cargo build --locked -p hyprcorrect
PYTHONDONTWRITEBYTECODE=1 python3 scripts/test-agent-integration.py
PYTHONDONTWRITEBYTECODE=1 python3 packaging/omarchy/tests/setup_security.py
# Optional installed Codex/Claude and multiplexer tests, using isolated homes:
HYPRCORRECT_TEST_AGENTS=1 python3 scripts/test-agent-integration.py InstalledAgents
```

Apps that use a different editor transport should get a documented, bounded
handoff capability with tests, reusing the existing native range-correction and
review logic. Do not add guessed screen coordinates, counted backspaces or
keystroke reconstruction as an app-specific fallback.
