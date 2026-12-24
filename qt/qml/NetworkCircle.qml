// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
import QtQuick
import Confluence

// The icon of a network on a circle of its colour.
Rectangle {
    id: circle
    property string name
    property int size: 40

    implicitWidth: size
    implicitHeight: size
    radius: size / 2
    Icon {
        anchors.centerIn: parent
        name: circle.name
        size: Math.round(circle.size * 0.55)
        color: "#ffffff"
    }
}
