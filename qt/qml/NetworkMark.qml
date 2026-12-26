// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
import QtQuick
import QtQuick.Templates as Base
import Confluence

// How a pack or a folder is on a network, in its heading: a switch for it.
// `mark`: {network, icon, color, look, tip}.
Base.AbstractButton {
    id: button
    required property var mark
    readonly property string look: mark.look
    // Dark networks would be lost on a dark background.
    readonly property color drawn: Theme.readable(mark.color, Theme.window)
    readonly property bool lit: look === "full" || look === "ring" || look === "half"

    implicitWidth: 44
    implicitHeight: 44
    enabled: look !== "busy"
    text: mark.tip
    Accessible.name: text
    Accessible.role: Accessible.CheckBox
    Accessible.checked: lit
    background: Item {
        Rectangle {
            anchors.centerIn: parent
            width: 40
            height: Math.min(40, parent.height)
            radius: 10
            visible: button.pressed || button.hovered || button.visualFocus
            color: button.pressed ? Theme.press : Theme.hover
            border.width: button.visualFocus ? 2 : 0
            border.color: Theme.accentText
        }
    }
    contentItem: Item {
        Item {
            id: circle
            anchors.centerIn: parent
            width: 28
            height: 28
            // The filled part: all of it, or the left half.
            Item {
                visible: button.look === "full" || button.look === "half"
                width: button.look === "half" ? 14 : 28
                height: 28
                clip: true
                Rectangle { width: 28; height: 28; radius: 14; color: button.mark.color }
            }
            Rectangle {
                visible: button.look === "ring" || button.look === "half"
                anchors.fill: parent
                radius: 14
                color: "transparent"
                border.width: 2
                border.color: button.drawn
            }
            Icon {
                visible: button.look !== "busy" && button.look !== "half"
                anchors.centerIn: parent
                name: button.mark.icon
                size: 16
                color: button.look === "full" ? "#ffffff" : button.look === "ring" ? button.drawn : Theme.dim
            }
            // White on the filled half.
            Item {
                visible: button.look === "half"
                x: 14
                width: 14
                height: 28
                clip: true
                Icon { x: -8; y: 6; name: button.mark.icon; size: 16; color: button.drawn }
            }
            Item {
                visible: button.look === "half"
                width: 14
                height: 28
                clip: true
                Icon { x: 6; y: 6; name: button.mark.icon; size: 16; color: "#ffffff" }
            }
            Rectangle {
                visible: button.look === "out"
                anchors.centerIn: parent
                width: 26
                height: 1.5
                rotation: -45
                antialiasing: true
                color: Theme.text
            }
            Icon {
                visible: button.look === "refused"
                anchors { right: parent.right; bottom: parent.bottom }
                name: "warning"
                size: 13
                color: Theme.readable(Theme.warning, Theme.window)
            }
            Loader {
                anchors.centerIn: parent
                active: button.look === "busy"
                sourceComponent: Spinner { size: 20 }
            }
        }
    }
    Loader {
        active: button.hovered
        sourceComponent: Tip { parent: button; text: button.text; visible: true }
    }
}
