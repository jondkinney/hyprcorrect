# Local input compatibility audit

Tested on Omarchy / Hyprland, **2026-09-08–09**. These are results for the specific
controls below, not a claim that every dialog or plugin inside each application
has been exercised. All drafts, browser profiles, documents, vaults, displays,
accessibility buses and clipboards used by the GUI fixtures were disposable.
No account messages, searches, builds or real file renames were submitted.

## Tested desktop applications

| Application | Controls exercised | Result and independent checks |
| --- | --- | --- |
| Chromium 152.0.7977.82 | Address bar; text input; textarea; rich `contenteditable` | Word/sentence edits, Unicode, caret and untouched suffix; DOM input events, native undo, retained bold formatting and clipboard MIME restoration |
| Brave 1.94.119 | Same browser controls | Same correction suite, including activation without an existing accessibility client |
| Chromium / Brave app windows | Two `--app` windows and an ordinary browser window sharing a profile/process; nested Draft-style composer; deeply nested ARIA/native dialogs | Empty/background fields, identical titles/drafts, oversized background trees, Unicode and chosen paragraph; DOM text/caret/events, review focus return and wrong-window refusal |
| Slack Desktop 4.51.191 | Signed-in, unaddressed new-message composer | Actual daemon word/sentence actions with the configured LLM, including text beside an emoji image; Unicode, caret, untouched suffix and native Undo checked; corrected sentence visually verified; test draft cleared, no message submitted |
| Firefox 155 | Address bar; text, search and URL inputs; textarea; rich `contenteditable` | Unicode, caret/suffix, actual DOM input events and retained formatting; password and identical-neighbor refusal |
| LibreOffice Writer 26.8.0 | Body paragraphs, including Unicode and surrounding formatted paragraphs | UNO document/caret readback; changed text, moved caret, identical neighboring paragraphs and existing selections refused |
| LibreOffice Calc 26.8.0 | Cell in edit mode | Correction committed to the cell and independently read back through UNO; uses verified paste |
| LibreOffice Draw / Impress 26.8.0 | Text shapes in edit mode | Actual shape contents verified through UNO after leaving edit mode |
| LibreOffice Math 26.8.0 | Formula source editor | Formula model verified through UNO after its normal F9 update |
| Obsidian 1.13.7 | CodeMirror note body; quick switcher | Editor-model readback, Unicode, chosen paragraph, focus round trip; another identical paragraph and cross-paragraph selections refused |
| Typora 1.14.9 | Markdown paragraph editor | Unicode, caret/suffix and saved private Markdown file verified using ordinary UI actions |
| Files / Nautilus 50.3 | Location bar; rename field | Exact text, caret and suffix readback; navigation/rename not submitted |
| CMake GUI 4.4.3 | Source directory; build directory combo; search | Three editable controls pass exact range/caret readback; no build/configure action |
| Qt Linguist 6.11.2 | Two editable translation-document controls | Exact range/caret readback in a private translation file |
| Qt Assistant 6.11.2 | Four index/search/filter/find controls | Exact range/caret readback |
| Qt D-Bus Viewer 6.11.2 | Filter | Exact range/caret readback on the private bus |
| Qt Designer 6.11.2 | Two enabled filter fields | Exact range/caret readback; three disabled controls excluded from correction tests |
| Pinta 3.1.2 | Layer Properties name | Exact range/caret readback; dialog not accepted |
| Xournal++ 1.3.7 | Search | Exact range/caret readback |
| Evince 48.4 | Search | Exact range/caret readback in a private PDF |

Native controls use a separate accessibility reader for verification. Browser
fixtures additionally inspect the DOM, Obsidian inspects its editor model, and
LibreOffice/Typora check actual document content rather than only an accessible
edit buffer. Corrections use the same native helper as the desktop shortcuts.
The desktop integration fixture also exercises word/sentence shortcuts and
review apply/cancel after navigation and focus changes.

## Shared widgets and terminal integrations

The widget suite exercises **13 real widget types** with seven replacement cases
each: word and sentence edits, changing length, non-ASCII source/replacement,
combining accents, and introducing/removing the first emoji. Every case checks
the resulting text, caret and suffix through the actual widget API.

| Toolkit | Widget types |
| --- | --- |
| GTK 3.24.52 | Entry, SearchEntry, TextView |
| GTK 4.22.4 | Entry, SearchEntry, TextView |
| Qt Widgets 6.11.2 | QLineEdit, editable QComboBox, QPlainTextEdit, QTextEdit |
| Qt Quick 6.11.2 | TextField, TextArea, editable ComboBox |

Slack Desktop 4.51.191 (Electron 43.4.0 / Chromium 150) was also tested with a
private, unsigned-in profile and a local synthetic rich-text editor loaded into
its actual renderer. Without `--force-renderer-accessibility`, both that fixture
and the running signed-in app expose no usable focused text. With the flag, word,
sentence and Unicode replacements pass independent DOM text, caret, suffix and
input-event checks. Additional fixtures preserve the exact DOM image node while
correcting text on either side, and refuse changes that would cross/remove or
insert an object marker. The signed-in new-message composer also passes the
word/sentence daemon actions after restarting Slack with the flag, including
correction beside an emoji image and accented text. A length-changing replacement
preserves the caret and suffix, and native Undo restores the draft. Two rapid
edits can share one Slack undo step; an isolated edit was also checked. The test
text and emoji were cleared afterward without sending a message. A local
desktop-launcher override retains the flag for subsequent launches.

Negative cases cover read-only, disabled and masked/password fields, and refusing
line breaks before changing single-line controls. GTK 4 also covers exposed
password/PIN input purposes. Separate GTK/Qt input-module fixtures exercise real
Fcitx5 deletion/insertion, stale input-method caches, field identity and review
focus return. The native Fcitx protocol suite checks sealed descriptors,
transaction ownership, unsupported/protected inputs and ignored deletion.

The existing shell/agent suites were also run locally: Bash correction and real
installed Codex/Claude Code drafts, including tmux and Herdr (ordinary and
persistent sessions). The agent suite reported 30 passed / 5 skipped. Kimi,
OpenCode, Pi and Crush have adapter-contract fixtures; that is not a real-app
certification for each installed harness. Zsh, cmux and Zellij were unavailable
for local live validation. No model prompt was submitted.

## Confirmed gaps and untested controls

- **Files search:** this version's custom GTK 4 entry publishes an editable role
  but no Text interface or usable caret. Acquisition is explicitly tested to
  fail without a fake empty snapshot. Generic GTK 4 SearchEntry passes; this is
  a limitation of Files' exposed control, not every GTK search field.
- **Authenticated composers:** Signal, Superhuman, HEY, Basecamp, Discord,
  WhatsApp and other installed webapp wrappers were not exercised in signed-in
  conversations. Browser/editor coverage does not certify every app's custom
  editor, attachment field or autosave behavior.
  Slack's channel/thread-specific composers and canvases remain untested; its
  live check used a fresh new-message draft without recipients.
  X's composer structure and shared browser process were inspected read-only;
  its reported false-empty acquisition was reproduced and fixed in disposable
  app windows. Its editor was also found 42 levels into the accessibility tree,
  beyond the former 32-level traversal cap. Nested-dialog regression tests
  reproduce that refusal and pass with the revised 128-level bound. No
  correction was applied to a signed-in X draft.
- **Blip / Quickshell 0.3.1:** the original package exposed application roots
  with zero accessible windows, even while Blip was visible. This reproduces in
  an isolated Quickshell fixture without loading conversations. Upstream's
  [accessibility initialization fix](https://github.com/quickshell-mirror/quickshell/commit/916a0dd90c)
  restores the windows; a local backport passes word/sentence/Unicode correction
  in real Quickshell TextField and TextArea-in-Flickable controls, with independent
  QML readback. The local backport package `0.3.1-1.1` is now installed and the
  running Omarchy Shell executable matches it. Read-only live metadata confirms
  that Blip's window and EditableText interfaces are exposed after restart.
  No conversation contents were inspected or live Blip correction applied.
  Ordinary Qt Quick widget tests cannot catch a Quickshell host initialization
  bug; other installations need the upstream fix in their system package too.
- **Other installed editors and controls:** Base database forms, document
  comments and specialized formula dialogs, Xournal++ canvas text, Kdenlive/OBS
  editors, every Omarchy QML application, numeric/date controls, and all
  open/save/import/export dialogs remain untested. LocalSend's initial private
  window exposed no tested editable surface; that does not classify all Flutter
  fields as unsupported.
- **Canvas-only, remote and terminal screens:** rendered pixels or a terminal
  grid do not identify an editable draft. Arbitrary TUIs still need an external
  editor or other explicit draft integration; multiplexer support alone cannot
  provide that information.
- **Metadata limits:** exposed password roles and common all-mask text are
  refused. A GTK 3 entry configured with a password input purpose but displaying
  clear text exposes neither that purpose nor a password role to AT-SPI in this
  version. It cannot be distinguished from an ordinary entry using that API.
  Applications must accurately expose sensitive-field semantics.
- **Transaction limits:** existing selections, changed source text/caret,
  unavailable interfaces, unresolved caret links, edits crossing embedded objects
  and fields above 8192
  reported text units / 32 KiB are refused. Writer/block editors correct within
  the current accessible paragraph; crossing paragraph boundaries is not
  inferred. A correction that would create/remove a block boundary is refused.

## Fixes found by this audit

The fixes are shared backend behavior, rather than a new adapter per application:

- Select the active top-level accessible window before traversing its editor,
  and retain/revalidate that window through replacement. Background Chromium
  and webapp windows can retain focused fields despite sharing a single PID.
  Neither an empty background input nor a large inactive tree can win lookup;
  window names, text and screen coordinates are not used as identity.
- Accommodate deep webapp layout trees with iterative traversal up to 128
  levels, still bounded by the original total time and 4096-object limits.
- Accept GTK 4's `SENSITIVE` and Writer's `ENABLED` conventions while still
  requiring editable text and a verified focused editor.
- Descend through focused containers such as editable Qt combo boxes.
- Verify deletion, explicitly place the insertion caret, and use Qt's actual
  UTF-16 insertion-length convention to prevent incorrect placement or garbage
  characters when inserting non-ASCII text.
- Decode Gecko's non-BMP accessibility padding without deleting genuine document
  characters. Use verified selection/paste where its advertised EditableText
  mutations do not perform the edit.
- Use verified paste for spreadsheet editors so their normal cell commit
  notifications occur.
- Resolve embedded text blocks through the editor's actual Hypertext caret
  link. Keep both the focused container and the selected paragraph's identity
  through review and replacement; verify copied bytes before pasting into a
  block editor.
- Refuse common password masks even when the toolkit omits a password role.
- Activate lazy accessibility bridges for the duration of an on-demand helper.
  A focus-event subscription is discarded without inspecting or storing events;
  text is still read only for the requested transaction. Allow asynchronous
  field publication within the existing lookup time/reference limits.

Relevant upstream contracts/implementations:
[AT-SPI insertion length](https://gnome.pages.gitlab.gnome.org/gtk/atspi2/method.EditableText.insert_text.html),
[Qt adaptor](https://github.com/qt/qtbase/blob/v6.11.2/src/gui/accessible/linux/atspiadaptor.cpp),
[Gecko EditableText](https://github.com/mozilla-firefox/firefox/blob/main/accessible/atk/nsMaiInterfaceEditableText.cpp),
[Gecko Unicode padding](https://github.com/mozilla-firefox/firefox/blob/main/accessible/atk/DOMtoATK.h),
[GTK password-role detection](https://github.com/GNOME/gtk/blob/4.22.2/gtk/gtkaccessible.c).

## Reproduce

See the [desktop backend test guide](../native/fcitx5/README.md#automated-validation)
for dependencies, native bridge builds and the individual test commands. Tests
default to `target/debug/hyprcorrect`; set `HYPRCORRECT_TEST_BINARY` to test a
release binary. These GUI suites are opt-in and are separate from Cargo's unit
tests and the native protocol tests already run in Linux CI.

The reusable `test-in-isolated-hyprland.py` wrapper creates a private compositor,
runtime, bus, full US virtual keyboard and headless output. It initially opens a
nested surface briefly, then closes it before running the app. All subsequent
keys and clipboard operations stay on that private display. The Xvfb fixtures
use their own display and bus as well. No user packages or settings are changed
by these test scripts.
