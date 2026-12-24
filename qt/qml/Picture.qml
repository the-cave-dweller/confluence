// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
import QtQuick
import Confluence

// A picture on disk. One that is animated moves as the user chose: always while
// it can be seen, three turns after a tap, or never. At rest it shows its first
// picture and holds no others.
Item {
    id: picture
    property string path
    property bool animated: false
    // Of its corners, in pixels of the screen, while it is still.
    property int radius: 0
    // Fills the item and is cropped, instead of being shown whole.
    property bool cover: false
    // Shown because the user opened it: that counts as a tap.
    property bool opened: false

    readonly property bool waits: animated && Motion.media === "tap" && turns === 0
    readonly property bool moves: animated && (Motion.media === "always" || (Motion.media === "tap" && turns > 0))
    // Left of those a tap gives.
    property int turns: opened ? 3 : 0

    // Takes a tap, if it is one that plays it.
    function play(): bool {
        if (!waits)
            return false;
        turns = 3;
        return true;
    }

    Loader {
        anchors.fill: parent
        sourceComponent: picture.moves ? moving : still
    }
    Component {
        id: still
        Image {
            source: picture.cover ? App.cover(picture.path, picture.radius) : App.picture(picture.path, picture.radius)
            sourceSize: Qt.size(Math.ceil(width * Screen.devicePixelRatio), Math.ceil(height * Screen.devicePixelRatio))
            fillMode: Image.PreserveAspectFit
        }
    }
    Component {
        id: moving
        AnimatedImage {
            objectName: "moving-picture"
            property int before: 0
            source: App.fileUrl(picture.path)
            cache: false
            playing: App.visible
            fillMode: picture.cover ? Image.PreserveAspectCrop : Image.PreserveAspectFit
            clip: picture.cover
            smooth: true
            mipmap: true
            onCurrentFrameChanged: {
                if (currentFrame < before && picture.turns > 0)
                    --picture.turns;
                before = currentFrame;
            }
        }
    }
    // A tap would play it.
    Rectangle {
        objectName: "play-mark"
        visible: picture.waits
        anchors { right: parent.right; bottom: parent.bottom; margins: 2 }
        width: 22
        height: 22
        radius: 11
        color: Qt.alpha(Theme.window, 0.85)
        Icon { anchors.centerIn: parent; size: 14; name: "play" }
    }
}
