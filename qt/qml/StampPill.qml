// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
import QtQuick
import Confluence

// The time of a message where it lies on a picture.
Rectangle {
    id: pill
    required property var message
    property int px: Theme.small

    width: stamp.width + 14
    height: stamp.height + 6
    radius: height / 2
    color: "#99000000"
    Stamp {
        id: stamp
        anchors.centerIn: parent
        message: pill.message
        px: pill.px
        dim: "#ffffff"
        accent: "#9fd0ff"
        failed: "#ffb4ab"
    }
}
