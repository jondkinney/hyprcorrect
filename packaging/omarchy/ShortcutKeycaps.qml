pragma ComponentBehavior: Bound

import QtQuick
import "CompanionSanitizer.js" as Sanitizer

Flow {
  id: root

  property string chord: ""
  property color foreground: "white"
  property real glyphSize: 17
  readonly property real unit: glyphSize / 17
  readonly property bool omarchyFontAvailable: Qt.fontFamilies().indexOf("omarchy") !== -1
  readonly property var tokens: Sanitizer.shortcutTokens(chord)
  property int layoutRevision: 0
  readonly property real naturalWidth: {
    var revision = layoutRevision
    if (keys.count === 0) return unbound.implicitWidth
    var result = Math.max(0, keys.count - 1) * spacing
    for (var i = 0; i < keys.count; i++) {
      var cap = keys.itemAt(i)
      if (cap) result += cap.implicitWidth
    }
    return result
  }

  spacing: Math.round(4 * unit)
  Accessible.name: tokens.length ? tokens.join(" + ") : "Unbound"

  Repeater {
    id: keys
    model: root.tokens
    onItemAdded: root.layoutRevision++
    onItemRemoved: root.layoutRevision++

    Rectangle {
      id: cap
      required property string modelData
      readonly property bool logo: Sanitizer.isSuperToken(modelData) && root.omarchyFontAvailable
      implicitWidth: Math.max(Math.round(22 * root.unit), glyph.implicitWidth + Math.round(10 * root.unit))
      width: Math.min(implicitWidth, root.width)
      height: Math.max(Math.round(22 * root.unit), glyph.implicitHeight + Math.round(2 * root.unit))
      radius: Math.round(4 * root.unit)
      color: Qt.alpha(root.foreground, 0.14)
      Accessible.name: modelData

      Text {
        id: glyph
        anchors.centerIn: parent
        width: Math.max(1, parent.width - Math.round(10 * root.unit))
        text: Sanitizer.shortcutGlyph(cap.modelData, root.omarchyFontAvailable)
        textFormat: Text.PlainText
        color: root.foreground
        font.family: cap.logo ? "omarchy" : "Adwaita Sans"
        font.pixelSize: root.glyphSize * (cap.logo ? 0.75 : 1)
        horizontalAlignment: Text.AlignHCenter
        wrapMode: Text.WrapAnywhere
      }
    }
  }

  Text {
    id: unbound
    visible: root.tokens.length === 0
    text: "Unbound"
    textFormat: Text.PlainText
    color: root.foreground
    opacity: 0.64
    font.family: "Adwaita Sans"
    font.pixelSize: root.glyphSize * 0.75
  }
}
