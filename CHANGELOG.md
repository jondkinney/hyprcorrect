# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.0.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

## [0.7.1](https://github.com/jondkinney/hyprcorrect/compare/v0.7.0...v0.7.1) - 2026-12-17

### Fixed

- *(setup)* accept launchers that other tools edited after setup
- *(prefs)* load app icons that a theme ships as symlinks

## [0.7.0](https://github.com/jondkinney/hyprcorrect/compare/v0.6.0...v0.7.0) - 2026-12-08

### Added

- *(setup)* add desktop accessibility setup with status, repair, and removal
- *(input)* replace Linux typing history with live editor transactions

### Fixed

- *(agent)* run wrapped CLIs under their own name, and hide our launchers from them
- *(accessibility)* correct text in more desktop apps and nested editors
- *(bridge)* refresh native review launchers across upgrades
- *(ci)* repair three checks that the lint failure had been hiding
- *(secrets)* persist Linux credentials in Secret Service
- *(tray)* keep running when the tray host starts after the daemon
- *(fcitx)* avoid oversized runtime pools in bounded input helpers
- *(ngrams)* build against every zip 2.x
- *(review)* align paired words using measured glyph positions
- *(docker)* authenticate explicit LanguageTool actions

### Other

- *(lint)* simplify three expressions that Rust 1.95 clippy rejects

### Added

- Accessibility section in Linux Preferences with status, desktop setup/repair,
  full Bash/Zsh setup and reversible desktop removal. Run the existing installer
  in the background, show copyable results and restart guidance, and prevent
  overlapping actions.
  Report desktop, Bash/Zsh startup blocks and TUI launchers independently,
  refresh after setup/removal, and distinguish saved configuration from live
  app/terminal compatibility.

- Explicit desktop accessibility setup alongside Bash/TUI installation. Enable
  GTK/Qt session settings, maintain supported Chromium/Electron and Omarchy
  webapp launcher flags, and provide status, repair and reversible uninstall.
  Preserve user options and backups, refresh generated package overrides on
  reruns, and test actual desktop launcher argument expansion in an isolated session.

- Local compatibility audit and reusable isolated Hyprland/Xvfb fixtures for
  GTK 3/4, Qt Widgets/Quick, Chromium/Brave/Firefox, LibreOffice, Obsidian,
  Typora and additional installed desktop application controls.
- Actual Quickshell input fixtures with independent QML text/caret readback,
  plus documentation of the upstream accessibility initialization fix needed
  for Blip and other inputs hosted by affected Quickshell versions.
- Isolated Slack runtime correction tests and documentation of its required
  accessibility startup flag, with independent DOM text/caret/event readback.
- General external-editor TUI bridge with shared built-in profiles for Codex,
  Claude Code, both Kimi handoffs, OpenCode, Pi and Crush. User TOML profiles,
  `input run`, `input profiles` and `htui` allow extension without rebuilding.
- Profile-derived automatic launchers, multi-key editor handoffs and recovery,
  a single executable editor path, and contract tests for every built-in profile.
- Optional Fcitx5 native addon for on-demand surrounding-text replacement,
  with live AT-SPI field/caret validation, sealed replacement descriptors and
  frontend acknowledgement. No typing history or key-event hook is used.
- Multiline AT-SPI range edits and verified selection/paste for Text-only
  fields, including Chromium. Preserve text after the caret, formatting outside
  the edited range and the regular clipboard's bounded MIME formats.
- Automated Fcitx protocol tests in Linux CI, real GTK/Qt input-module fixtures,
  and Chromium word/sentence/rich-text tests covering input events and undo.
- Shell setup installs automatic Codex/Claude/Kimi launchers for terminal
  invocations, including scripts and multiplexer children using the configured
  PATH. All arguments pass through; pipes and `HYPRCORRECT_DISABLE=1` bypass the
  bridge. Original binaries and custom shell commands are preserved.
- On-demand Linux draft correction for Codex, Claude Code and Kimi via private
  external-editor handoffs, with explicit agent launchers and failure recovery.
- Single-chord Ctrl+Alt+F/G terminal widgets and forwarding of the desktop
  correction chords into the focused terminal/Herdr pane.
- Omarchy `setup` entry point and `input install/uninstall bash|zsh` for backed-up,
  repeatable shell configuration with managed source blocks.
- Direct Bash/Zsh input correction using the shell's actual text and cursor.
- Optional Linux AT-SPI correction and review for focused editable fields.

### Fixed

- Verify a connection to the actual accessibility bus during desktop status
  checks. A discovery service returning a stale socket now reports an error
  instead of showing the desktop as ready.
- Correct text beside embedded images, including Slack's emoji images, without
  replacing the images. Keep the editable parent at a caret immediately before
  an inline image, and refuse edits that cross, remove or introduce object markers.
- Traverse deeply nested web editors: X's composer is over 40 accessibility
  levels deep and was excluded by the former 32-level limit. Allow up to 128
  levels while retaining the same total time/object bounds; cover nested modal
  composers with the reported sentence.
- Select and retain the active accessible window before finding its editor.
  Chromium browser and webapp windows share a process and can retain focused
  background fields; those fields no longer cause false empty snapshots or
  consume the active window's lookup budget. Revalidate window identity on apply.
- Activate lazy accessibility bridges on demand and wait for their focused
  field within the existing lookup limits; cover Brave without a pre-existing
  accessibility client. No keyboard/text-event subscription or history is used.
- Handle GTK 4 editable states, focused Qt containers, explicit insertion-caret
  placement and Qt's UTF-16 insertion length. Refuse common masked values even
  when an entry omits its password role.
- Decode Gecko's Unicode accessibility padding and use verified paste for its
  nonfunctional EditableText operations and spreadsheet cell commit handling.
- Follow actual accessibility caret links into block editors, retaining both
  the focused editor and paragraph identity and verifying selected bytes before
  replacement. Refuse another identical paragraph or a cross-block selection.
- Accept LibreOffice Writer's focused editable paragraphs without requiring
  the optional `SENSITIVE` state. Derive Unicode/UTF-16 offsets from the actual
  accessible text and count, including newly inserted emoji, and keep failed
  acquisitions distinct from genuinely empty fields. Continue past inaccessible
  sibling branches; add desktop and isolated-display Writer regression tests.
- Report unavailable desktop text access without claiming the field itself is
  uneditable; cover Chromium address-bar corrections in the browser fixture.
- Keep the Fcitx D-Bus helper within its memory limit on larger machines by
  sharing the async-io runtime with the tray instead of starting a CPU-sized
  Tokio worker pool. Exercise the protocol with a large worker-count setting.
- Refresh existing terminal bridge launchers so reviews use the installed build
  after an upgrade. Select and validate the native executable for each operation,
  keeping it fixed until completion; test upgrades through an existing bridge.
- Align review cards with shared padding and measured glyph positions in both
  Vim and word-edit modes. Preserve leading quotes and real whitespace, keep
  smart-apostrophe contractions and combining marks together, and share wrap
  boundaries without adding alignment spaces to the replacement.
- Persist Linux LLM credentials through Secret Service instead of the volatile
  kernel keyring. Migrate still-live keys, verify writes, and show read failures
  with a Retry control. Test persistence across a private keyring daemon restart.
- Recognize restricted local Docker sockets and authenticate explicit
  LanguageTool actions through polkit. Passive status checks never prompt;
  Install / Start reuses an existing managed container.
- Avoid rendering a stale review layout while closing after an edit removes
  a word; cover the closing frames with headless and desktop regression tests.
- Remove Linux typed-history correction and counted backspace replacement.
  Route directly to the focused shell/agent or AT-SPI input, without the old
  history-sequence guard; unsupported fields are left untouched.
- Retain only modifier state and explicit shortcut recording on Linux, remove
  obsolete typing-delay controls, and rename the bar pause control accordingly.
- Show complete bar-menu shortcuts with the same modifier glyphs and Super logo
  as Preferences; wrap longer chords instead of eliding their modifiers.
- Float and center Review/Escalate windows on Lua-configured Hyprland, restoring
  their placement rule before each popup opens, including after config reloads.
- Route terminal Review and Escalate through the actual shell/agent draft,
  preserving Apply, Cancel, edited suggestions and LLM escalation in the popup.
- Allow Escalate to start a review from the prompt and isolate terminal reviews
  from the daemon's shared review state.
- Remove launch argument filtering so `codex --yolo`, resumed sessions and
  future CLI flags cannot silently bypass the correction bridge.
- Publish daemon controls only after signal handlers are ready, preventing an
  early correction request from terminating a restarting daemon.
- Cancel stale replacements after cursor movement, clicks, queued input or edits
  made while a correction/review is pending.
- Replace only the requested word; remove nearby-word guesses, End-based
  navigation and the implicit select/copy fallback.
- Refuse synthetic deletion while trigger modifiers remain held.

## [0.6.0](https://github.com/jondkinney/hyprcorrect/compare/v0.5.0...v0.6.0) - 2026-08-29

### Fixed

- *(omarchy)* harden companion trust boundary
- *(security)* harden native I/O boundaries
- *(filesystem)* enumerate cleanup through directory descriptors
- *(test)* canonicalize macOS temp roots
- *(build)* promote openat modes on macOS

## [0.5.0](https://github.com/jondkinney/hyprcorrect/compare/v0.4.1...v0.5.0) - 2026-08-29

### Added

- *(omarchy)* add Quickshell bar companion
- *(corrections)* preserve emoji across sentence fixes

### Fixed

- *(build)* gate Linux-only clap import
- *(hyprland)* register hotkeys through Lua bindings

## [0.4.1](https://github.com/jondkinney/hyprcorrect/compare/v0.4.0...v0.4.1) - 2026-06-07

### Added

- *(macos)* kinetic rubber-band scroll in prefs
- *(macos)* auto-relaunch on Accessibility grant
- *(macos)* prefs Dock, native scroll, Docker UX

### Other

- *(macos)* ship the rubber-band scroll in the prebuild

## [0.4.0](https://github.com/jondkinney/hyprcorrect/compare/v0.3.0...v0.4.0) - 2026-06-05

### Added

- *(macos)* add macOS platform backend

## [0.3.0](https://github.com/jondkinney/hyprcorrect/compare/v0.2.6...v0.3.0) - 2026-06-05

### Fixed

- harden correction emit + review popup UX

## [0.2.6](https://github.com/jondkinney/hyprcorrect/compare/v0.2.5...v0.2.6) - 2026-06-04

### Fixed

- *(scroll)* mouse wheel no longer triggers kinetic over-scroll

### Other

- update Cargo.lock dependencies

## [0.2.5](https://github.com/jondkinney/hyprcorrect/compare/v0.2.4...v0.2.5) - 2026-06-04

### Fixed

- *(prefs)* enable vsync to cap the kinetic-scroll render rate

### Other

- update Cargo.lock dependencies
- bump kanso to 0.1.3 (over-scroll fixes + final tune)

## [0.2.4](https://github.com/jondkinney/hyprcorrect/compare/v0.2.3...v0.2.4) - 2026-06-04

### Other

- update Cargo.lock dependencies
- bump kanso to 0.1.2 (fixes the prefs scroll frame-rate leak)

## [0.2.3](https://github.com/jondkinney/hyprcorrect/compare/v0.2.2...v0.2.3) - 2026-06-04

### Other

- update Cargo.lock dependencies
- bump kanso to 0.1.1 for the macOS-tuned scroll feel

## [0.2.2](https://github.com/jondkinney/hyprcorrect/compare/v0.2.1...v0.2.2) - 2026-06-03

### Other

- rustfmt the prefs footer overlay
- depend on published kanso 0.1.0 instead of the path dep
- *(prefs)* reset section scroll to top on navigation
- *(prefs)* rework the action footer — "Quit" + stale-daemon relaunch overlay
- *(prefs)* pad the content bottom to match the sides
- *(review)* kinetic scroll momentum
- *(prefs)* kinetic scroll_view + searchable app-picker combo
- *(prefs)* route running-app blocklist picker through kanso app_picker
- *(prefs)* route editable_combo through kanso
- *(prefs)* route info_icon through kanso::widgets::info_icon
- *(review)* bring the review popup under the kanso theme
- *(prefs)* adopt kanso widgets + decouple font install
- *(kanso)* styles+scrollbar, font dedup, dirty footer
- *(kanso)* use kanso's control treatment for inputs/buttons
- *(kanso)* delegate text/nav helpers to the design system

## [0.2.1](https://github.com/jondkinney/hyprcorrect/compare/v0.2.0...v0.2.1) - 2026-05-31

### Fixed

- *(macos)* gate the daemon review-llm flow to Linux

## [0.2.0](https://github.com/jondkinney/hyprcorrect/compare/v0.1.3...v0.2.0) - 2026-05-31

### Added

- *(providers)* wire all LLM backends + LanguageTool fallback toggle
- *(review)* key glyphs, per-command vim help, open prefs on Ask LLM
- *(prefs)* vim-start review option; tiling; n-gram + UI polish
- *(prefs)* multi-provider LLM config with tabs, per-backend keys
- *(review)* escalate to the LLM on demand + LanguageTool n-gram install
- *(review)* word-diff column alignment, adaptive width, wrap line-height
- *(review)* responsive popup, revert-to-original, suggestion list
- *(review)* gather ranked per-word backup suggestions
- *(review)* per-option word definitions (offline default, online opt-in)
- *(prefs)* one-click "Download n-grams" button
- *(languagetool)* request the picky rule level
- *(emit)* type newlines as Shift+Enter so multi-line edits don't submit
- *(prefs)* remove the "Clear" links from the Hotkeys page
- *(review)* Add word definition line
- *(prefs)* cap floating window width at 900 via compositor resize
- *(prefs)* editable combo opens below the field; styling pass
- *(prefs)* show app-downloaded n-grams (read-only) with a Remove option
- *(prefs)* track n-grams separately from the LanguageTool container
- *(review)* vim spell-suggest (z=), multi-line fix, Esc, field wrap
- *(review)* column-align the Original in vim mode too
- *(review)* picking a suggestion advances to the next correction
- *(vimedit)* undo, redo, and repeat
- *(review)* align each correction directly under the word it replaces
- *(vimedit)* Home and End keys
- *(review)* backup-suggestion dropdown under the focused field
- *(vimedit)* virtualedit-style vertical navigation
- *(review)* squiggle underlines + borderless auto-sized fields
- *(review)* inline word-edit and Ctrl+E vim modes in the review popup

### Fixed

- *(review)* hide "Ask LLM" when the correction is already the LLM's
- *(prefs)* code-fence class-name caption; drop dead maxsize rule
- *(prefs)* tile by default; cap floating width; persist n-gram folder
- *(prefs)* vernier-style code pills; dropdown width; portal float
- *(hotkeys)* record chord modifiers in canonical CTRL+SHIFT+ALT+SUPER order
- *(prefs)* widen blocklist app picker so its Add button aligns
- *(review)* correct vim caret/squiggle anchoring under the 1.5× line-height
- *(review)* match vim mode's vertical spacing + line-height to word mode
- *(review)* keep the vim caret tight against a word after cw
- *(prefs)* render "Reload n-grams" as a framed button
- *(prefs)* hard-cap floating width via runtime max_size (no overshoot)
- *(prefs)* uniform 30px controls, fixed float, 900px cap, privacy polish
- *(prefs)* equal control heights, balanced padding, Save on key row
- *(prefs)* non-focused border on inputs; right-align Save provider
- *(prefs)* dropdown width, flush scrollbar, combo height, bar padding
- *(prefs)* stop combos overflowing the right margin; n-gram Browse + details
- *(prefs)* cap form column width so inputs don't clip on wide windows
- *(prefs)* correct LanguageTool URL label — it's the base URL
- *(review)* size the popup wide enough to keep the sentence on one line
- *(review)* fold trailing punctuation into a word's column

### Other

- *(prefs)* drop the floating-width cap entirely
- *(prefs)* tidy Providers page with info icons + framed Remove
- *(prefs)* clarify the "Reload n-grams" tooltip
- *(prefs)* move the n-gram folder field below the n-grams controls
- *(review)* roomier action buttons with a filled primary

## [0.1.3](https://github.com/jondkinney/hyprcorrect/compare/v0.1.2...v0.1.3) - 2026-05-28

### Added

- *(app)* add install-desktop subcommand for cargo-install users

### Fixed

- *(app)* gate install-desktop to Linux so macOS builds

### Other

- *(app)* install desktop integration once, not every daemon start

## [0.1.2](https://github.com/jondkinney/hyprcorrect/compare/v0.1.1...v0.1.2) - 2026-05-28

### Added

- *(core)* bind fix_sentence and review by default

## [0.1.1](https://github.com/jondkinney/hyprcorrect/compare/v0.1.0...v0.1.1) - 2026-05-28

### Fixed

- *(icon)* make SVG square so AppStream/Flatpak accept it

## [0.1.0](https://github.com/jondkinney/hyprcorrect/releases/tag/v0.1.0) - 2026-05-27

### Added

- *(linux)* publish brand icon + .desktop to XDG launcher paths
- bundled brand icon drives prefs sidebar + SNI tray
- *(core+linux)* sentence context for LanguageTool word-fix
- *(linux)* provider-aware correction toasts
- *(core+linux+ui)* LanguageTool provider integration
- *(core+linux)* hybrid nearby-word fallback with end-anchored emit
- *(core)* LLM-driven fix-word with sentence context
- *(core)* caret-aware buffer + mid-buffer correction emit path
- *(linux)* float the review popup via hyprctl windowrule
- *(ipc)* daemon singleton + prefs auto-spawns the daemon

### Other

- cargo fmt
- M1 Linux: keyboard-driven correction MVP ([#1](https://github.com/jondkinney/hyprcorrect/pull/1))
- scaffold the workspace (M0)
