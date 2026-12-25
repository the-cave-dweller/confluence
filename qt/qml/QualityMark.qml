// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
import QtQuick
import Confluence

// The mark on the better copy of a picture or a video. The usual copy has none.
Rectangle {
    objectName: "quality"
    property string quality
    property int px: Math.round(Theme.fontSize * 0.68)

    visible: quality === "hd"
    width: words.width + 10
    height: words.height + 4
    radius: 4
    color: "#8c000000"
    Txt {
        id: words
        anchors.centerIn: parent
        text: "HD"
        color: "#ffffff"
        font.pixelSize: parent.px
        font.weight: Font.Bold
        wrapMode: Text.NoWrap
    }
}
