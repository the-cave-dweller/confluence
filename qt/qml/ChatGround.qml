// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
import QtQuick
import Confluence

// What a conversation has behind it, over its colour: a pattern or a picture.
Item {
    id: ground
    // The name tests find the pattern by.
    property string pattern: "chat-pattern"

    // One small tile that is repeated, with a pixel of its own for each one of
    // the screen. Nothing of it is drawn again when the messages move.
    Image {
        objectName: ground.pattern
        readonly property real dense: Screen.devicePixelRatio
        visible: Theme.tile !== ""
        width: Math.ceil(parent.width * dense)
        height: Math.ceil(parent.height * dense)
        scale: 1 / dense
        transformOrigin: Item.TopLeft
        source: Theme.tile
        sourceSize: Qt.size(Math.round(Theme.tileSide * dense), Math.round(Theme.tileSide * dense))
        fillMode: Image.Tile
        horizontalAlignment: Image.AlignLeft
        verticalAlignment: Image.AlignTop
    }
    Image {
        id: picture
        anchors.fill: parent
        source: App.picture(Theme.wallpaper, 0)
        // As large as a screen at most, whatever the photo is.
        sourceSize: Theme.wallpaper ? Qt.size(2560, 2560) : Qt.size(0, 0)
        fillMode: Image.PreserveAspectCrop
        clip: true
    }
    // The picture is made darker, so that what stands on it is read.
    Rectangle {
        objectName: ground.pattern + "-dim"
        anchors.fill: parent
        visible: opacity > 0 && picture.status === Image.Ready
        color: "#000000"
        opacity: Theme.wallpaper ? Theme.wallpaperDim / 100 : 0
    }
}
