// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
import QtQuick
import QtQuick.Templates as Base
import Confluence

Base.ScrollBar {
    id: bar
    implicitWidth: 10
    implicitHeight: 10
    padding: 2
    visible: size < 1
    contentItem: Rectangle {
        implicitWidth: 6
        implicitHeight: 6
        radius: 3
        color: Theme.text
        opacity: bar.pressed ? 0.6 : bar.hovered ? 0.45 : bar.active ? 0.3 : 0
        Behavior on opacity { NumberAnimation { duration: Motion.normal } }
    }
}
