// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
import QtQuick
import Confluence

// How many there are to read. Without any it takes no room.
Rectangle {
    id: badge
    property int count: 0
    property bool muted: false

    visible: count > 0
    width: count > 0 ? Math.max(20, number.implicitWidth + 12) : 0
    height: 20
    radius: 10
    color: muted ? Qt.alpha(Theme.text, 0.3) : Theme.accent
    Txt {
        id: number
        anchors.centerIn: parent
        text: badge.count > 99 ? "99+" : badge.count
        color: badge.muted ? Theme.text : Theme.onAccent
        font.pixelSize: 12
        font.weight: Font.Bold
        wrapMode: Text.NoWrap
    }
}
