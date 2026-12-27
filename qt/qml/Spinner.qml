// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
import QtQuick
import Confluence

// Something is being waited for. It turns only while it can be seen, and not
// at all with motion off: its fading dots tell enough beside some words.
Item {
    id: spinner
    property int size: 40
    implicitWidth: size
    implicitHeight: size
    Repeater {
        model: 8
        Rectangle {
            required property int index
            readonly property real part: spinner.size / 40
            x: (17 + 15 * Math.cos(index * Math.PI / 4)) * part
            y: (17 + 15 * Math.sin(index * Math.PI / 4)) * part
            width: 6 * part
            height: 6 * part
            radius: 3 * part
            color: Theme.accentText
            opacity: 0.2 + 0.1 * index
        }
    }
    RotationAnimation on rotation { from: 0; to: 360; duration: Motion.turn; loops: Animation.Infinite; running: Motion.on && spinner.visible && App.visible }
}
