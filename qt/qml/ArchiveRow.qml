// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
import QtQuick
import QtQuick.Templates as Base
import Confluence

// The first row of the list, which leads to the archived chats and says how
// many of them are unread.
Base.AbstractButton {
    id: row
    required property var measure

    objectName: "archive-row"
    height: measure.height
    text: T.of("Archived")
    Accessible.name: text
    background: Item {
        Rectangle {
            anchors { fill: parent; leftMargin: 6; rightMargin: 6; topMargin: 1; bottomMargin: 1 }
            radius: 12
            color: row.pressed ? Theme.press : row.hovered || row.visualFocus ? Theme.hover : "transparent"
        }
    }
    contentItem: Item {
        Rectangle {
            id: face
            x: 16
            anchors.verticalCenter: parent.verticalCenter
            width: row.measure.avatar
            height: width
            radius: width / 2
            color: Qt.alpha(Theme.text, 0.1)
            Icon { anchors.centerIn: parent; name: "folder"; size: Math.round(parent.width * 0.45) }
        }
        Txt {
            anchors { left: face.right; leftMargin: 14; right: badge.left; rightMargin: 8; verticalCenter: parent.verticalCenter }
            text: row.text
            font.weight: Font.DemiBold
            wrapMode: Text.NoWrap
            elide: Text.ElideRight
        }
        CountBadge {
            id: badge
            objectName: "archive-count"
            anchors { right: parent.right; rightMargin: 18; verticalCenter: parent.verticalCenter }
            count: Chats.archivedUnread
            muted: true
        }
    }
}
