// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
import QtQuick
import Confluence

// A message that was found while searching the list of chats.
ListRow {
    id: row
    required name
    required avatar
    required networkIcon
    required networkColor
    required time
    required property string account
    required property string chat
    required property string message
    required property bool archived
    required property string sender
    // Escaped, with the match in bold.
    required property string excerpt

    objectName: "found-message"
    tagged: archived
    Txt {
        id: from
        visible: text !== ""
        height: parent.height
        width: Math.min(Math.ceil(implicitWidth), Math.round(parent.width * 0.4))
        verticalAlignment: Text.AlignVCenter
        text: row.sender ? row.sender + ":" : ""
        wrapMode: Text.NoWrap
        elide: Text.ElideRight
    }
    Txt {
        anchors { left: from.right; leftMargin: from.visible ? 5 : 0; right: parent.right }
        height: parent.height
        verticalAlignment: Text.AlignVCenter
        textFormat: Text.StyledText
        text: row.excerpt
        color: Theme.dim
        wrapMode: Text.NoWrap
        elide: Text.ElideRight
        maximumLineCount: 1
    }
}
