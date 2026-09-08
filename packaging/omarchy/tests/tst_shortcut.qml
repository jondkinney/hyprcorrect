import QtQuick
import QtTest
import ".." as Companion
import "../CompanionSanitizer.js" as Sanitizer

TestCase {
  id: test
  name: "Shortcut"
  when: windowShown
  width: 420
  height: 240

  Component {
    id: shortcutComponent
    Companion.ShortcutKeycaps { width: 180 }
  }

  function caps(view) {
    return Array.from(view.children).filter(function(child) { return "modelData" in child })
  }

  function verifyVisibleCaps(view, count) {
    var keys = caps(view)
    compare(keys.length, count)
    keys.forEach(function(cap) {
      verify(cap.width > 0 && cap.height > 0)
      verify(cap.x >= 0 && cap.x + cap.width <= view.width + 1)
      verify(cap.y >= 0 && cap.y + cap.height <= view.height + 1)
      compare(cap.children[0].truncated, false)
      compare(cap.children[0].textFormat, Text.PlainText)
    })
  }

  function test_full_hyper_chord_keeps_every_modifier_visible() {
    var view = createTemporaryObject(shortcutComponent, test, { chord: "CTRL+SHIFT+ALT+SUPER+F" })
    verify(view)
    tryVerify(function() { return view.naturalWidth > 100 && view.height > 0 })
    wait(30)
    var glyphs = caps(view).map(function(cap) { return cap.children[0].text })
    compare(glyphs.join(""), "⌃⇧⌥" + (view.omarchyFontAvailable ? "\ue900" : "⌘") + "F")
    verifyVisibleCaps(view, 5)
    verify(view.height < 40)
  }

  function test_narrow_rows_wrap_without_losing_keys() {
    var view = createTemporaryObject(shortcutComponent, test, { width: 70, chord: "CTRL+SHIFT+ALT+SUPER+PAGEUP" })
    tryVerify(function() { return view.height > 44 })
    verifyVisibleCaps(view, 5)
    compare(caps(view)[4].children[0].text, "PgUp")
  }

  function test_external_text_stays_bounded_and_plain() {
    var input = "<b>unsafe</b>\n\u202e" + "x".repeat(200)
    var view = createTemporaryObject(shortcutComponent, test, { width: 120, chord: input })
    tryVerify(function() { return view.height > 22 })
    compare(view.tokens.length, 1)
    verify(view.tokens[0].length <= 96)
    verify(view.tokens[0].indexOf("\u202e") === -1)
    verifyVisibleCaps(view, 1)
    compare(Sanitizer.shortcutGlyph("SUPER", false), "⌘")
    compare(Sanitizer.shortcutTokens(" + ctrl + option + plus + ").join(","), "CTRL,OPTION,PLUS")
  }
}
