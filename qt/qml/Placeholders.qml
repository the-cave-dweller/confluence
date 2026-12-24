// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
import QtQuick
import Confluence

// Rows without anything in them yet, for as long as there is nothing to say.
Item {
    id: placeholders
    readonly property color ink: Qt.alpha(Theme.text, 0.08)
    clip: true
    Column {
        Repeater {
            model: 5
            Item {
                width: placeholders.width
                height: 68
                Rectangle { x: 16; width: 44; height: 44; radius: 22; anchors.verticalCenter: parent.verticalCenter; color: placeholders.ink }
                Rectangle { x: 74; y: 19; width: 120; height: 10; radius: 5; color: placeholders.ink }
                Rectangle { x: 74; y: 39; width: 200; height: 10; radius: 5; color: placeholders.ink }
            }
        }
    }
}
