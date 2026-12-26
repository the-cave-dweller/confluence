// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
import QtQuick
import Confluence

// A line of a conversation that nobody sent: a day, or what happened there.
Rectangle {
    property alias text: words.text
    property alias weight: words.font.weight
    anchors.horizontalCenter: parent.horizontalCenter
    width: words.width + 24
    height: words.height + 8
    radius: Math.min(12, height / 2)
    color: Theme.plate
    border.width: 1
    border.color: Qt.alpha(Theme.onPlate, 0.13)
    Txt {
        id: words
        anchors.centerIn: parent
        width: Math.min(implicitWidth, parent.parent.width - 60)
        color: Theme.onPlate
        font.pixelSize: Theme.small
        horizontalAlignment: Text.AlignHCenter
    }
}
