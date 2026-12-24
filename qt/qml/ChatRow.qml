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
    required property string networkColor
    required property string via
    readonly property bool current: App.chatShown && Chat.account === account && Chat.chat === chat
    readonly property color ground: current ? Qt.alpha(Theme.accent, 0.24) : pressed ? Theme.press : hovered || visualFocus ? Theme.hover : "transparent"
    // Where every chat is of one network there is nothing to tell apart.
    readonly property bool marked: Chats.marked && networkIcon !== ""

    objectName: "chat-row"
    height: 68
    Accessible.name: name
    onClicked: App.pickChat(account, chat)
    background: Item {
        Rectangle {
            anchors { fill: parent; leftMargin: 6; rightMargin: 6; topMargin: 1; bottomMargin: 1 }
            radius: 12
            color: row.ground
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
        // Its network, on a corner of the picture. The ring is what lies
        // behind the row.
        Rectangle {
            objectName: "network-badge"
            visible: row.marked && !Theme.networkEdge
            anchors { right: face.right; bottom: face.bottom; margins: -2 }
            width: 22
            height: 22
            radius: 11
            color: Qt.tint(Theme.window, row.ground)
            Rectangle {
                anchors { fill: parent; margins: 2 }
                radius: 9
                color: row.networkColor
                Icon { anchors.centerIn: parent; name: row.networkIcon; size: 11; color: "#ffffff" }
            }
        }
        // Or at the side of the row.
        Rectangle {
            objectName: "network-edge"
            visible: row.marked && Theme.networkEdge
            anchors { top: parent.top; bottom: parent.bottom; topMargin: 7; bottomMargin: 7 }
            x: 7
            width: 3
            radius: 1.5
            color: row.networkColor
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
            anchors { right: through.left; rightMargin: through.visible ? 6 : 0; baseline: title.baseline }
            text: row.time
            color: row.unread > 0 && !row.muted ? Theme.accentText : Theme.dim
            font.pixelSize: Theme.small
            wrapMode: Text.NoWrap
        }
        // The account it comes through.
        Txt {
            id: through
            objectName: "chat-via"
            visible: text !== ""
            anchors { right: parent.right; rightMargin: 18; baseline: title.baseline }
            width: visible ? Math.min(implicitWidth, 110) : 0
            text: row.via
            color: Theme.dim
            font.pixelSize: Theme.small
            wrapMode: Text.NoWrap
            elide: Text.ElideRight
        }
        Txt {
            anchors { left: title.left; right: badge.left; rightMargin: 8; top: title.bottom; topMargin: 3 }
            text: row.preview
            color: Theme.dim
            wrapMode: Text.NoWrap
            elide: Text.ElideRight
            maximumLineCount: 1
        }
        CountBadge {
            id: badge
            anchors { right: parent.right; rightMargin: 18; top: stamp.bottom; topMargin: 5 }
            count: row.unread
            muted: row.muted
        }
    }
}
