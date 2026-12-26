// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
import QtQuick
import QtQuick.Templates as Base
import Confluence

// A ready-made theme: a small conversation in its colours, with its name.
Base.AbstractButton {
    id: button
    // As `Theme.presets` tells of it.
    property var theme
    property bool worn: false

    width: 88
    height: 4 + 4 + 96 + 8 + name.height + 4
    Accessible.name: theme.title
    Accessible.role: Accessible.RadioButton
    Accessible.checked: worn
    background: Rectangle { radius: 14; color: button.pressed ? Theme.press : button.hovered ? Theme.hover : "transparent" }
    contentItem: Item {
        Rectangle {
            id: chat
            x: 8
            y: 8
            width: 72
            height: 96
            radius: 12
            color: button.theme.background
            // One can be as light as what is behind it.
            border.width: 1
            border.color: Qt.alpha(Theme.text, 0.18)
            Rectangle { x: 8; y: 14; width: 40; height: 24; radius: 8; color: button.theme.theirs }
            Rectangle { x: parent.width - 48; y: 46; width: 40; height: 24; radius: 8; color: button.theme.mine }
        }
        Rectangle {
            anchors { fill: chat; margins: -4 }
            visible: button.worn || button.visualFocus
            radius: 16
            color: "transparent"
            border.width: 2
            border.color: button.worn ? Theme.accentText : Theme.text
        }
        Rectangle {
            objectName: "preset-worn"
            anchors { right: chat.right; bottom: chat.bottom; margins: 4 }
            visible: button.worn
            width: 20
            height: 20
            radius: 10
            color: Theme.accent
            Icon { anchors.centerIn: parent; name: "check"; size: 14; color: Theme.onAccent }
        }
        Txt {
            id: name
            anchors { top: chat.bottom; topMargin: 8; horizontalCenter: parent.horizontalCenter }
            text: button.theme.title
            font.pixelSize: 12
            font.weight: button.worn ? Font.DemiBold : Font.Normal
            wrapMode: Text.NoWrap
        }
    }
}
