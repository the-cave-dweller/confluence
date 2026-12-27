// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
import QtQuick
import QtQuick.Templates as Base
import Confluence

// A sticker in a grid, or the grey place of one that is not here yet.
Base.AbstractButton {
    id: tile
    required property real atX
    required property real atY
    required property real wide
    required property bool gap
    required property string sticker
    required property string path
    required property var badges
    required property bool isPicked
    property int side: 72
    // A round check in its corner tells whether it is selected.
    property bool selecting: false
    signal held()

    readonly property int picture: side - 14
    property real drawn: pressed ? Motion.pressed : 1
    Behavior on drawn { NumberAnimation { duration: Motion.press } }

    x: atX
    y: atY
    width: wide
    height: side
    enabled: !gap
    text: T.of("Sticker")
    Accessible.name: text
    Accessible.role: selecting ? Accessible.CheckBox : Accessible.Button
    Accessible.checked: isPicked
    onPressAndHold: held()
    OtherTap { onTapped: tile.held() }
    background: Item {
        Rectangle {
            readonly property int rim: tile.gap ? 5 : 2
            anchors.centerIn: parent
            width: Math.min(parent.width, tile.gap ? tile.side : parent.width) - 2 * rim
            height: parent.height - 2 * rim
            radius: 12
            color: tile.isPicked ? Qt.alpha(Theme.accent, 0.25) : tile.gap || tile.pressed ? Theme.press : tile.hovered ? Theme.hover : "transparent"
            border.width: tile.visualFocus ? 2 : 0
            border.color: Theme.accentText
        }
    }
    contentItem: Item {
        scale: tile.drawn
        Image {
            id: image
            anchors.centerIn: parent
            width: Math.min(tile.picture, tile.width - 6)
            height: tile.picture
            visible: !tile.gap
            source: tile.gap ? "" : App.picture(tile.path, 0)
            sourceSize: Qt.size(tile.picture * Screen.devicePixelRatio, tile.picture * Screen.devicePixelRatio)
            fillMode: Image.PreserveAspectFit
        }
        // The networks that have it.
        Row {
            anchors { right: image.right; bottom: image.bottom; rightMargin: -3; bottomMargin: -3 }
            spacing: 2
            Repeater {
                model: tile.badges
                Rectangle {
                    required property var modelData
                    width: 18
                    height: 18
                    radius: 9
                    color: Theme.window
                    NetworkCircle { anchors.centerIn: parent; size: 16; name: parent.modelData.icon; color: parent.modelData.color }
                }
            }
        }
        Rectangle {
            visible: tile.selecting && !tile.gap
            anchors { right: image.right; top: image.top; rightMargin: -2; topMargin: -2 }
            width: 22
            height: 22
            radius: 11
            color: tile.isPicked ? Theme.accent : Qt.alpha(Theme.window, 0.75)
            border.width: tile.isPicked ? 0 : 2
            border.color: Theme.dim
            Icon { anchors.centerIn: parent; visible: tile.isPicked; name: "check"; size: 15; color: Theme.onAccent }
        }
    }
}
