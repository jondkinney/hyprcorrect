# Hyprcorrect for the Omarchy bar

Install the native Hyprcorrect application first, then add and configure the
companion:

```sh
omarchy plugin add https://github.com/jondkinney/hyprcorrect.git --enable
~/.config/omarchy/plugins/io.github.jondkinney.hyprcorrect/setup
```

`setup` runs the native `hyprcorrect setup` command. It enables desktop
accessibility, updates supported Chromium/Electron and Omarchy webapp launchers,
and adds Bash input integration to `~/.bashrc`. Desktop changes are reversible
with `hyprcorrect desktop uninstall`; rerun `hyprcorrect desktop setup` after
adding or updating apps, and use `hyprcorrect desktop status` to check settings.
See [desktop setup](../../docs/desktop-setup.md) for coverage and limits.
These actions are also available in the native **Preferences → Accessibility**
section, including a Bash/Zsh selector for full setup and copyable results.
Log out and back in for session settings, and fully quit/reopen affected apps
for their launcher flags. Open a new terminal to use the configured
desktop correction chords, or Ctrl+Alt+F (word) and Ctrl+Alt+G (sentence).
Review and Escalate use Ctrl+Alt+R/L, or their configured desktop chords, and
return Apply/Cancel decisions to the originating shell or agent draft.
The integration automatically enables draft correction for normal `codex`,
`claude`, `kimi`, `opencode`, `pi`, and `crush` commands (Linux, `/usr/bin/python3`). All TTY launches attach
the bridge, with arguments unchanged; pipes and `HYPRCORRECT_DISABLE=1` bypass it.
Private launchers under `${XDG_DATA_HOME:-$HOME/.local/share}/hyprcorrect/bin`
also cover children and multiplexer panes that inherit the configured PATH.
Existing aliases/functions and completions are preserved. The optional
`hcodex`, `hclaude`, and `hkimi` names remain available. After sourcing
`~/.bashrc`, relaunch or resume existing agents to enable the adapter; the
multiplexer server can keep running. Their editor reload
returns the caret to the end of the draft; see the main README for limits.
Run `hyprcorrect input profiles` to see the effective catalog. Compatible TUIs
and custom shortcuts can be added in `~/.config/hyprcorrect/tui-profiles.toml`
without rebuilding; rerun setup when adding command names. See the
[TUI bridge guide](../../docs/tui-bridge.md).
The native binary must include the desktop installer and TUI bridge;
update older builds first. For a custom build, use
`setup --binary /absolute/path/to/hyprcorrect`.

The launcher checks `~/.local/bin`, `~/.cargo/bin`, then `/usr/bin` for the
native binary. It pins and validates the executable before launching it.
Setup backs up each changed profile, preserves its original permissions and
other contents, and updates an existing managed block instead of duplicating it.
`hyprcorrect input uninstall bash` removes only that block, leaving the shared
launchers for other configured shells. Removing the bar
plugin does not remove shell integration or the native application.

Plugin loading and enabling are passive. The explicit `setup` command does not
install packages, build the application, or restart the daemon.

The companion replaces Hyprcorrect's StatusNotifier tray icon while its native
bar widget is attached. If the widget, Quickshell, or its bridge exits, the
daemon makes the existing tray item active again on the next 500 ms heartbeat.

Left-click opens compact controls for pause/resume, quick and smart provider
routing, Vim review mode, and the current keybindings. Middle-click toggles
pause; right-click opens Hyprcorrect's full Preferences window.

Secrets, provider endpoints, LanguageTool installation, hotkey recording,
review behavior, and per-app privacy intentionally remain in Preferences.
The QML side only receives bounded status JSON from the native bridge, renders
external strings as plain text, and invokes fixed native subcommands without
shell interpolation. The bridge pins and launches the executable belonging to
the running daemon; it never resolves a fallback command from `PATH`.
