// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
import QtQuick
import Confluence

// Something is being waited for. It turns only while it can be seen, and not
// at all with motion off: its fading dots tell enough beside some words.
Item {
    id: spinner
    implicitWidth: 40
    implicitHeight: 40
    Repeater {
        model: 8
        Rectangle {
            required property int index
            x: 17 + 15 * Math.cos(index * Math.PI / 4)
            y: 17 + 15 * Math.sin(index * Math.PI / 4)
            width: 6
            height: 6
            radius: 3
            color: Theme.accentText
            opacity: 0.2 + 0.1 * index
        }
    }
    RotationAnimation on rotation { from: 0; to: 360; duration: 900; loops: Animation.Infinite; running: Motion.on && spinner.visible && App.visible }
}
