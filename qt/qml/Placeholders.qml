// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
import QtQuick
import Confluence

// Rows without anything in them yet, for as long as there is nothing to say.
Item {
    id: placeholders
    // {avatar, height}, those of the rows.
    required property var measure
    readonly property color ink: Qt.alpha(Theme.text, 0.08)
    clip: true
    Column {
        Repeater {
            model: 5
            Item {
                width: placeholders.width
                height: placeholders.measure.height
                Rectangle { id: face; x: 16; width: placeholders.measure.avatar; height: width; radius: width / 2; anchors.verticalCenter: parent.verticalCenter; color: placeholders.ink }
                Rectangle { anchors { left: face.right; leftMargin: 14 } y: parent.height / 2 - 15; width: 120; height: 10; radius: 5; color: placeholders.ink }
                Rectangle { anchors { left: face.right; leftMargin: 14 } y: parent.height / 2 + 5; width: 200; height: 10; radius: 5; color: placeholders.ink }
            }
        }
    }
}
