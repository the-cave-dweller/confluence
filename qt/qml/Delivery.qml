// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
import QtQuick
import Confluence

// How far a message of the user got: beside it, and in the list of chats.
Txt {
    // Nothing without one.
    property string status
    property color dim: Theme.dim
    property color accent: Theme.accentText
    property color failed: Theme.error
    readonly property var signs: ({ pending: "◷", sent: "✓", delivered: "✓✓", read: "✓✓", failed: "⚠" })

    visible: text !== ""
    text: signs[status] ?? ""
    Accessible.name: status === "failed" ? T.of("Not sent") : text
    color: status === "failed" ? failed : status === "read" ? accent : dim
    font.pixelSize: Theme.small
    font.letterSpacing: text === "✓✓" ? -4 : 0
    rightPadding: text === "✓✓" ? 4 : 0
    font.weight: status === "read" ? Font.Bold : Font.Normal
    wrapMode: Text.NoWrap
}
