// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
import QtQuick
import QtQuick.Templates as Base
import Confluence

// Nobody has written in the conversation yet: how to begin it, also with one
// tap.
Column {
    id: greeting
    property real most: 320
    spacing: 12
    onVisibleChanged: if (visible) Library.ensureLoaded()

    Rectangle {
        anchors.horizontalCenter: parent.horizontalCenter
        width: words.width + 32
        height: words.height + 16
        radius: Math.min(20, height / 2)
        color: Theme.card
        border.width: 1
        border.color: Theme.line
        Txt {
            id: words
            anchors.centerIn: parent
            width: Math.min(Math.ceil(implicitWidth), greeting.most - 32)
            text: T.of("No messages yet. Say hello!")
            horizontalAlignment: Text.AlignHCenter
        }
    }
    Row {
        anchors.horizontalCenter: parent.horizontalCenter
        spacing: 6
        Repeater {
            model: greeting.visible ? Library.greetings : []
            Base.AbstractButton {
                id: sticker
                required property var modelData
                objectName: "greeting-sticker"
                width: 84
                height: 84
                padding: 6
                text: T.of("Sticker")
                Accessible.name: text
                onClicked: Chat.sendSticker(modelData.id)
                contentItem: Item { Picture { anchors.fill: parent; path: sticker.modelData.path; animated: sticker.modelData.animated } }
                background: Rectangle {
                    radius: 12
                    color: sticker.pressed ? Theme.press : sticker.hovered ? Theme.hover : "transparent"
                    border.width: sticker.visualFocus ? 2 : 0
                    border.color: Theme.accentText
                }
            }
        }
    }
}
