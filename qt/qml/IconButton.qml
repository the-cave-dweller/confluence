// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
import QtQuick
import QtQuick.Templates as Base
import Confluence

// A button of only an icon. `text` is its name, for screen readers and tips.
Base.AbstractButton {
    id: button
    property string name
    property int size: 22
    property color color: checked ? Theme.accentText : Theme.text
    // A filled one: the main action of its place.
    property bool filled: false
    property color fill: Theme.accent
    property color ink: Theme.onAccent
    // From the edge to its round background.
    property int rim: 2
    // It goes down under a finger: what is in it, and not the button, or a tap at
    // its edge would be outside of it.
    property real drawn: pressed ? Motion.pressed : 1
    Behavior on drawn { NumberAnimation { duration: Motion.press } }
    // Whoever used it knows what it is, and its tip would lie over what it
    // opened: there is none until the pointer comes back.
    property bool used: false
    onPressedChanged: if (pressed) used = true
    onHoveredChanged: if (!hovered) used = false

    implicitWidth: 44
    implicitHeight: 44
    opacity: enabled ? 1 : 0.4
    Accessible.name: text
    contentItem: Item {
        scale: button.drawn
        Sign {
            anchors.centerIn: parent
            name: button.name
            size: button.size
            color: button.filled ? button.ink : button.color
        }
    }
    background: Item {
        scale: button.drawn
        Rectangle {
            anchors.centerIn: parent
            width: Math.min(parent.width, parent.height) - 2 * button.rim
            height: width
            radius: width / 2
            color: button.filled ? button.fill : button.checked ? Qt.alpha(Theme.accent, 0.22) : "transparent"
            border.width: button.visualFocus ? 2 : 0
            border.color: Theme.accentText
            Rectangle {
                anchors.fill: parent
                radius: parent.radius
                visible: button.pressed || button.hovered
                color: button.pressed ? Theme.press : Theme.hover
            }
        }
    }
    Loader {
        active: button.hovered && !button.used && button.text !== ""
        sourceComponent: Tip { parent: button; text: button.text; visible: true }
    }
}
