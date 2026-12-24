// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
import QtQuick
import Confluence

// Only shows `on`, like `Toggle`: one of several that can be chosen.
Rectangle {
    property bool on: false
    implicitWidth: 22
    implicitHeight: 22
    radius: 6
    color: on ? Theme.accent : "transparent"
    border.width: on ? 0 : 2
    border.color: Theme.dim
    Icon { anchors.centerIn: parent; visible: parent.on; name: "check"; size: 16; color: Theme.onAccent }
}
