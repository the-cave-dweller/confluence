// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
import QtQuick
import QtQuick.Templates as Base
import Confluence

Base.AbstractButton {
    id: row
    required property string account
    required property string chat
    required property string name
    required property string avatar
    required property string preview
    required property string time
    required property int unread
    required property bool muted
    required property string networkIcon
    readonly property bool current: App.chatShown && Chat.account === account && Chat.chat === chat

    objectName: "chat-row"
    height: 68
    Accessible.name: name
    onClicked: App.openChat(account, chat)
    background: Item {
        Rectangle {
            anchors { fill: parent; leftMargin: 6; rightMargin: 6; topMargin: 1; bottomMargin: 1 }
            radius: 12
            color: row.current ? Qt.alpha(Theme.accent, 0.24) : row.pressed ? Theme.press : row.hovered || row.visualFocus ? Theme.hover : "transparent"
        }
    }
    contentItem: Item {
        Avatar {
            id: face
            x: 16
            anchors.verticalCenter: parent.verticalCenter
            name: row.name
            path: row.avatar
        }
        // The network of the account, on a corner of the picture.
        Rectangle {
            anchors { right: face.right; bottom: face.bottom; rightMargin: -5; bottomMargin: -3 }
            width: 20
            height: 20
            radius: 10
            color: Theme.window
            Icon { anchors.centerIn: parent; name: row.networkIcon; size: 14 }
        }
        Txt {
            id: title
            anchors { left: face.right; leftMargin: 14; right: stamp.left; rightMargin: 8; top: parent.top; topMargin: 12 }
            text: row.name
            font.weight: Font.DemiBold
            wrapMode: Text.NoWrap
            elide: Text.ElideRight
        }
        Txt {
            id: stamp
            anchors { right: parent.right; rightMargin: 18; baseline: title.baseline }
            text: row.time
            color: row.unread > 0 && !row.muted ? Theme.accentText : Theme.dim
            font.pixelSize: Theme.small
            wrapMode: Text.NoWrap
        }
        Txt {
            anchors { left: title.left; right: badge.left; rightMargin: 8; top: title.bottom; topMargin: 3 }
            text: row.preview
            color: Theme.dim
            wrapMode: Text.NoWrap
            elide: Text.ElideRight
            maximumLineCount: 1
        }
        Rectangle {
            id: badge
            visible: row.unread > 0
            anchors { right: parent.right; rightMargin: 18; top: stamp.bottom; topMargin: 5 }
            width: visible ? Math.max(20, count.implicitWidth + 12) : 0
            height: 20
            radius: 10
            color: row.muted ? Qt.alpha(Theme.text, 0.3) : Theme.accent
            Txt {
                id: count
                anchors.centerIn: parent
                text: row.unread > 99 ? "99+" : row.unread
                color: row.muted ? Theme.text : Theme.onAccent
                font.pixelSize: 12
                font.weight: Font.Bold
                wrapMode: Text.NoWrap
            }
        }
    }
}
