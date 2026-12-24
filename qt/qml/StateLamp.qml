// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
import QtQuick
import Confluence

// How something is doing: a dot of its colour and a word.
Row {
    id: lamp
    // `well`, `trying`, `failed` or `off`.
    property string light
    property string word
    // As wide as it may be; longer words go on in a second line.
    property int most: 200
    readonly property color color: ({ well: Theme.success, trying: Theme.warning, failed: Theme.error })[light] ?? Theme.dim

    spacing: 6
    Rectangle {
        anchors.verticalCenter: parent.verticalCenter
        width: 10
        height: 10
        radius: 5
        color: lamp.color
    }
    Txt {
        anchors.verticalCenter: parent.verticalCenter
        width: Math.min(implicitWidth, lamp.most)
        text: lamp.word
        // The dot has the colour itself, this one is to be read.
        color: lamp.light === "off" ? Theme.dim : Theme.readable(lamp.color, Theme.card)
        font.pixelSize: Theme.small
    }
}
