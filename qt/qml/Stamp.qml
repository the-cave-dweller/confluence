// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
import QtQuick
import Confluence

// When a message was sent and how far it got.
Row {
    id: stamp
    required property var message
    property int px: Theme.small
    property color dim: Theme.dim
    // Of what stands out: a message that was read, and one that was not sent.
    property color read: Theme.accentText
    property color failed: Theme.error

    spacing: 5
    Txt {
        text: (stamp.message.edited ? T.of("edited") + " · " : "") + stamp.message.time
        color: stamp.dim
        font.pixelSize: stamp.px
        wrapMode: Text.NoWrap
    }
    Txt {
        readonly property var signs: ({ pending: "◷", sent: "✓", delivered: "✓✓", read: "✓✓", failed: "⚠ " + T.of("Not sent") })
        visible: text !== ""
        text: signs[stamp.message.status] ?? ""
        color: stamp.message.status === "failed" ? stamp.failed : stamp.message.status === "read" ? stamp.read : stamp.dim
        font.pixelSize: stamp.px
        font.letterSpacing: text === "✓✓" ? -4 : 0
        rightPadding: text === "✓✓" ? 4 : 0
        font.weight: stamp.message.status === "read" ? Font.Bold : Font.Normal
        wrapMode: Text.NoWrap
    }
}
