// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
import QtQuick
import Confluence

// How many there are to read. Without any it takes no room.
Rectangle {
    id: badge
    property int count: 0
    property bool muted: false
    // Whose they are: a row that is used again counts those of another chat.
    property string of
    // It pops when there are more than it said before.
    property int known: 0
    property string knownOf
    function look() {
        if (count > known && of === knownOf)
            pop.run();
        known = count;
        knownOf = of;
    }
    Component.onCompleted: {
        known = count;
        knownOf = of;
    }
    // Both of them are told by then.
    onCountChanged: Qt.callLater(look)
    onOfChanged: Qt.callLater(look)
    Pop { id: pop; target: badge }

    visible: count > 0
    width: count > 0 ? Math.max(20, number.implicitWidth + 12) : 0
    height: 20
    radius: 10
    // Of a chat that makes no sound: grey, and as easy to read.
    readonly property color still: Qt.tint(Theme.window, Qt.alpha(Theme.text, 0.45))
    color: muted ? still : Theme.accent
    Txt {
        id: number
        anchors.centerIn: parent
        text: badge.count > 99 ? "99+" : badge.count
        color: badge.muted ? Theme.readable(Theme.text, badge.still) : Theme.onAccent
        font.pixelSize: 12
        font.weight: Font.Bold
        wrapMode: Text.NoWrap
    }
}
