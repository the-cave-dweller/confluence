// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
import QtQuick
import QtQuick.Templates as Base
import Confluence

// A picture or a video in a conversation, at the size it will have before it
// is here. A tap opens it, or asks for its file, or stops asking.
Base.AbstractButton {
    id: tile
    required property var message
    required property var holder
    // Its time lies on it when nothing is written under it.
    property bool stamped: false
    readonly property bool here: message.fileState === "here"
    readonly property bool video: message.kind === "video"
    readonly property size box: Chat.box(message.pictureWidth, message.pictureHeight, !(Ui.host?.narrow ?? true))
    readonly property int corner: Math.max(2, Math.min(14, Theme.radius - 3))
    // Of what lies on it, which has no more room when the text is large.
    readonly property int px: Math.min(holder.smallPx, 15)
    // What stands in for it, or the file itself, which is here while it leaves.
    readonly property string shown: (here || message.goesUp) && !video ? message.path : message.thumbnail

    objectName: "media-tile"
    // Smaller where there is less room.
    width: Math.min(box.width, holder.room)
    height: Math.round(box.height * width / box.width)
    padding: 0
    Accessible.name: message.file + (centre.action ? ", " + centre.action : "")
    onClicked: {
        if (!here || video || !(picture.item?.play() ?? false))
            Chat.touch(message.message);
    }
    onPressAndHold: holder.openMenu(Qt.point(pressX, pressY))

    component Pill: Rectangle {
        property alias text: words.text
        width: words.width + 14
        height: words.height + 6
        radius: height / 2
        color: "#99000000"
        Txt {
            id: words
            anchors.centerIn: parent
            // Inside the tile, whatever it says.
            width: Math.min(implicitWidth, tile.width - 30)
            color: "#ffffff"
            font.pixelSize: tile.px
            wrapMode: Text.NoWrap
            elide: Text.ElideRight
        }
    }

    background: Rectangle {
        radius: tile.corner
        color: tile.video ? "#26262b" : Qt.alpha(tile.holder.ink, 0.12)
        border.width: tile.visualFocus ? 2 : 0
        border.color: Theme.accentText
    }
    contentItem: Item {
        Loader {
            id: picture
            anchors.fill: parent
            active: (tile.here || tile.message.goesUp) && tile.message.animated && !tile.video
            sourceComponent: Picture { path: tile.message.path; animated: true; cover: true }
        }
        Image {
            visible: !picture.active
            anchors.fill: parent
            source: picture.active ? "" : App.cover(tile.shown, Math.round(tile.corner * Screen.devicePixelRatio))
            sourceSize: Qt.size(Math.ceil(width * Screen.devicePixelRatio), Math.ceil(height * Screen.devicePixelRatio))
            fillMode: Image.Stretch
            // The preview stays until the picture is read.
            retainWhileLoading: true
        }
        Column {
            visible: tile.video || !tile.here
            anchors.centerIn: parent
            spacing: 6
            MediaMark {
                id: centre
                anchors.horizontalCenter: parent.horizontalCenter
                size: tile.video ? 52 : 44
                view: tile.message.fileState
                percent: tile.message.percent
                stoppable: tile.message.stoppable
                up: tile.message.goesUp
            }
            Pill {
                objectName: "media-note"
                anchors.horizontalCenter: parent.horizontalCenter
                visible: text !== ""
                text: tile.message.note
            }
        }
        Pill {
            visible: tile.video && tile.message.length > 0
            x: 6
            y: 6
            text: "▶ " + App.clock(tile.message.length)
        }
        Rectangle {
            visible: tile.stamped
            anchors { right: parent.right; bottom: parent.bottom; margins: 6 }
            width: stamp.width + 14
            height: stamp.height + 6
            radius: height / 2
            color: "#99000000"
            Stamp {
                id: stamp
                anchors.centerIn: parent
                message: tile.message
                px: tile.px
                dim: "#ffffff"
                accent: "#9fd0ff"
                failed: "#ffb4ab"
            }
        }
    }
}
