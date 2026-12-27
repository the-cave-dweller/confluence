// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
import QtQuick
import Confluence

// A picture on disk. One that is animated moves as the user chose: always while
// it can be seen, three turns after a tap, or never. At rest, and while others
// play, it shows its first picture and holds no others.
Item {
    id: picture
    property string path
    property bool animated: false
    // Of its corners, in pixels of the screen, while it is still.
    property int radius: 0
    // Fills the item and is cropped, instead of being shown whole.
    property bool cover: false
    // Plays as large and as fast as its file says, and not as a sticker does.
    property bool whole: false
    // What stands in for it is shown while its file is not here.
    property bool stands: false
    // Shown because the user opened it: that counts as a tap.
    property bool opened: false

    readonly property bool waits: animated && Motion.media === "tap" && turns === 0
    // Whether it plays if it has a place among the few that do at once, which
    // `Cast` gives, and whether it does.
    readonly property bool wants: animated && App.visible && (Motion.media === "always" || (Motion.media === "tap" && turns > 0))
    property bool chosen: false
    readonly property bool moves: wants && chosen
    onWantsChanged: Cast.look()
    onAnimatedChanged: enter()
    Component.onCompleted: enter()
    function enter() {
        if (animated)
            Cast.join(picture);
        else
            Cast.leave(picture);
    }
    // Left of those a tap gives.
    property int turns: opened ? 3 : 0

    // Takes a tap, if it is one that plays it.
    function play(): bool {
        if (!waits)
            return false;
        turns = 3;
        return true;
    }
    function turned() {
        if (turns > 0)
            --turns;
    }

    // Its first picture is there until the first of those that move is.
    Blend {
        anchors.fill: parent
        visible: !(playing.item?.drawn ?? false)
        stands: picture.stands
        source: picture.cover ? App.cover(picture.path, picture.radius) : App.picture(picture.path, picture.radius)
        sourceSize: Qt.size(Math.ceil(width * Screen.devicePixelRatio), Math.ceil(height * Screen.devicePixelRatio))
        fillMode: Image.PreserveAspectFit
    }
    // One that rests lets go of all the others.
    Loader {
        id: playing
        anchors.fill: parent
        active: picture.moves
        sourceComponent: picture.whole ? asFile : asSticker
    }
    Component {
        id: asSticker
        ReelItem {
            objectName: "moving-picture"
            path: picture.path
            onTurned: picture.turned()
        }
    }
    Component {
        id: asFile
        AnimatedImage {
            objectName: "moving-picture"
            readonly property bool drawn: status === AnimatedImage.Ready
            property int before: 0
            source: App.fileUrl(picture.path)
            cache: false
            fillMode: picture.cover ? Image.PreserveAspectCrop : Image.PreserveAspectFit
            clip: picture.cover
            smooth: true
            mipmap: true
            onCurrentFrameChanged: {
                const again = currentFrame < before;
                before = currentFrame;
                if (again)
                    picture.turned();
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
