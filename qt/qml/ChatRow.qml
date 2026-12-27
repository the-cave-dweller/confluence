// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
import QtQuick
import Confluence

// A chat: who it is with, what was said last and in which state it is.
ListRow {
    id: row
    required name
    required avatar
    required networkIcon
    required networkColor
    required muted
    required time
    required via
    required property string account
    required property string chat
    required property int unread
    // It was marked by hand as one to read.
    required property bool flagged
    required property bool pinned
    required property bool archived
    required property string sender
    // An icon instead of the sign the preview begins with.
    required property string sign
    required property string preview
    required property bool deleted
    required property string delivery
    required property bool typing
    // What waits to be sent in it. While it is on screen its entry says so.
    required property string draft
    readonly property bool waits: draft !== "" && !typing && !current

    objectName: "chat-row"
    lit: unread > 0 || flagged
    status: delivery
    tagged: Chats.searching && archived
    current: App.chatShown && Chat.account === account && Chat.chat === chat
    picked: Ui.about === ChatMenu.key(account, chat)
    Accessible.description: typing ? words.text : waits ? from.text + " " + draft : (sender ? sender + ": " : "") + preview
    onClicked: App.pickChat(account, chat)
    // A finger that stays does not open the chat.
    onPressAndHold: ChatMenu.open(row, account, chat, Qt.point(pressX, pressY))
    Keys.onMenuPressed: ChatMenu.open(row, account, chat)
    Keys.onPressed: event => {
        if (event.key === Qt.Key_F10 && event.modifiers === Qt.ShiftModifier) {
            event.accepted = true;
            ChatMenu.open(row, account, chat);
        }
    }

    Txt {
        id: from
        objectName: "chat-from"
        visible: text !== ""
        height: parent.height
        width: Math.min(Math.ceil(implicitWidth), Math.round(parent.width * 0.4))
        verticalAlignment: Text.AlignVCenter
        text: row.waits ? T.of("Draft:") : row.sender && !row.typing ? row.sender + ":" : ""
        color: row.waits ? Theme.error : Theme.text
        wrapMode: Text.NoWrap
        elide: Text.ElideRight
    }
    Icon {
        id: mark
        objectName: "chat-sign"
        visible: row.sign !== "" && !row.typing && !row.waits
        anchors { left: from.right; leftMargin: from.visible && visible ? 5 : 0; verticalCenter: parent.verticalCenter }
        width: visible ? size : 0
        name: row.sign
        size: 15
        color: Theme.dim
    }
    Txt {
        id: words
        objectName: "chat-preview"
        anchors { left: mark.right; leftMargin: from.visible || mark.visible ? 5 : 0; right: ends.left; rightMargin: 8 }
        height: parent.height
        verticalAlignment: Text.AlignVCenter
        text: row.typing ? T.of("typing…") : row.waits ? row.draft : row.preview
        color: row.typing ? Theme.accentText : Theme.dim
        font.italic: row.deleted && !row.typing && !row.waits
        wrapMode: Text.NoWrap
        elide: Text.ElideRight
        maximumLineCount: 1
    }
    Row {
        id: ends
        anchors { right: parent.right; verticalCenter: parent.verticalCenter }
        spacing: 6
        Icon {
            objectName: "chat-pinned"
            visible: row.pinned
            anchors.verticalCenter: parent.verticalCenter
            name: "pin"
            size: 14
            color: Theme.dim
        }
        CountBadge {
            objectName: "chat-count"
            count: row.unread
            of: row.account + "\n" + row.chat
            muted: row.muted
            anchors.verticalCenter: parent.verticalCenter
        }
        // Marked by hand, it has nothing to count.
        Rectangle {
            objectName: "chat-dot"
            visible: row.flagged && row.unread === 0
            anchors.verticalCenter: parent.verticalCenter
            width: 12
            height: 12
            radius: 6
            color: row.muted ? Qt.alpha(Theme.text, 0.45) : Theme.accent
        }
    }
    OtherTap {
        parent: row
        onTapped: point => ChatMenu.open(row, row.account, row.chat, point.position)
    }
}
