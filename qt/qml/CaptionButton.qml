// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
import QtQuick
import QtQuick.Templates as Base
import Confluence

// An icon with its name under it. With `round` the icon is in a circle.
Base.AbstractButton {
    id: button
    property string name
    property string caption: text
    property color ink: Theme.text
    property bool round: false

    implicitWidth: Math.max(72, words.implicitWidth + 8)
    implicitHeight: round ? 76 : 56
    Accessible.name: text
    background: Item {
        Rectangle {
            visible: !button.round && (button.pressed || button.hovered || button.visualFocus)
            anchors.fill: parent
            radius: 10
            color: button.pressed ? Theme.press : Theme.hover
            border.width: button.visualFocus ? 2 : 0
            border.color: Theme.accentText
        }
    }
    contentItem: Item {
        Rectangle {
            id: circle
            anchors.horizontalCenter: parent.horizontalCenter
            y: button.round ? 0 : 6
            width: button.round ? 48 : 24
            height: width
            radius: width / 2
            color: button.round ? Qt.alpha(button.ink, button.pressed ? 0.28 : button.hovered ? 0.2 : 0.12) : "transparent"
            border.width: button.round && button.visualFocus ? 2 : 0
            border.color: Theme.accentText
            Icon { anchors.centerIn: parent; name: button.name; size: 22; color: button.ink }
        }
        Txt {
            id: words
            anchors { top: circle.bottom; topMargin: button.round ? 6 : 3; horizontalCenter: parent.horizontalCenter }
            width: Math.min(implicitWidth, button.width)
            text: button.caption
            color: button.round ? Theme.text : button.ink
            font.pixelSize: Theme.small
            wrapMode: Text.NoWrap
            elide: Text.ElideRight
        }
    }
    Loader {
        active: button.hovered && button.text !== button.caption
        sourceComponent: Tip { parent: button; text: button.text; visible: true }
    }
}
