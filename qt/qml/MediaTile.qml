// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
import QtQuick
import QtQuick.Templates as Base
import Confluence

// A picture or a video in a conversation, at the size it will have before it
// is here, or in its place in an album. A tap opens it, or asks for its file,
// or stops asking.
Base.AbstractButton {
    id: tile
    required property var message
    required property var holder
    // Its time lies on it when nothing is written under it.
    property bool stamped: false
    // Its place in an album, as `Chat.grid` gives it; whether that is too small
    // for words, and whether the time lies under what is in the middle of it.
    property var cell: null
    property bool small: false
    property bool lifted: false
    // How many come after it that have no place. They are behind it.
    readonly property int more: cell?.more ?? 0
    readonly property int corners: cell?.corners ?? 15
    readonly property bool here: message.fileState === "here"
    readonly property bool video: message.kind === "video"
    readonly property size box: Chat.box(message.pictureWidth, message.pictureHeight, !(Ui.host?.narrow ?? true))
    readonly property int corner: Math.max(2, Math.min(14, Theme.radius - 3))
    // Of what lies on it, which has no more room when the text is large.
    readonly property int px: Math.min(holder.smallPx, 15)
    readonly property int up: lifted ? -Math.round(px * 0.55) : 0
    // What stands in for it, or the file itself, which is here while it leaves.
    readonly property string shown: (here || message.goesUp) && !video ? message.path : message.thumbnail

    objectName: "media-tile"
    // Smaller where there is less room.
    width: cell ? cell.w : Math.min(box.width, holder.room)
    height: cell ? cell.h : Math.round(box.height * width / box.width)
    padding: 0
    Accessible.name: [message.file, more > 0 ? "+" + more : "", small ? message.note : "", more > 0 ? "" : centre.action].filter(text => text !== "").join(", ")
    onClicked: {
        if (more > 0)
            Ui.host.view(message.message);
        else if (!here || video || !(picture.item?.play() ?? false))
            Chat.touch(message.message);
    }
    onPressAndHold: holder.openMenu(mapToItem(holder, pressX, pressY), message.message)

    component Pill: Rectangle {
        property alias text: words.text
        width: words.width + (tile.small ? 10 : 14)
        height: words.height + (tile.small ? 2 : 6)
        radius: height / 2
        color: "#99000000"
        Txt {
            id: words
            anchors.centerIn: parent
            // Inside the tile, whatever it says.
            width: Math.min(implicitWidth, tile.width - 30)
            color: "#ffffff"
            font.pixelSize: tile.small ? Math.round(tile.px * 0.85) : tile.px
            wrapMode: Text.NoWrap
            elide: Text.ElideRight
        }
    }

    background: Rectangle {
        topLeftRadius: tile.corners & 1 ? tile.corner : 0
        topRightRadius: tile.corners & 2 ? tile.corner : 0
        bottomLeftRadius: tile.corners & 4 ? tile.corner : 0
        bottomRightRadius: tile.corners & 8 ? tile.corner : 0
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
            source: picture.active ? "" : App.cover(tile.shown, Math.round(tile.corner * Screen.devicePixelRatio), tile.corners)
            sourceSize: Qt.size(Math.ceil(width * Screen.devicePixelRatio), Math.ceil(height * Screen.devicePixelRatio))
            fillMode: Image.Stretch
            // The preview stays until the picture is read, and the usual copy
            // until the better one is.
            retainWhileLoading: true
        }
        Column {
            visible: tile.more === 0 && (tile.video || !tile.here)
            anchors.centerIn: parent
            anchors.verticalCenterOffset: tile.up
            spacing: 6
            MediaMark {
                id: centre
                anchors.horizontalCenter: parent.horizontalCenter
                size: tile.small ? 32 : tile.video ? 52 : 44
                view: tile.message.fileState
                percent: tile.message.percent
                stoppable: tile.message.stoppable
                up: tile.message.goesUp
            }
            Pill {
                objectName: "media-note"
                anchors.horizontalCenter: parent.horizontalCenter
                visible: text !== "" && !tile.small
                text: tile.message.note
            }
        }
        // How many more there are.
        Rectangle {
            visible: tile.more > 0
            anchors.fill: parent
            topLeftRadius: tile.corners & 1 ? tile.corner : 0
            topRightRadius: tile.corners & 2 ? tile.corner : 0
            bottomLeftRadius: tile.corners & 4 ? tile.corner : 0
            bottomRightRadius: tile.corners & 8 ? tile.corner : 0
            color: "#80000000"
            Txt {
                objectName: "album-more"
                anchors.centerIn: parent
                anchors.verticalCenterOffset: tile.up
                text: "+" + tile.more
                color: "#ffffff"
                font.pixelSize: Math.round(tile.px * 1.5)
                font.weight: Font.Bold
                wrapMode: Text.NoWrap
            }
        }
        // What it is. In a small one there is little room above the middle.
        Row {
            x: tile.small ? 4 : 6
            y: x
            spacing: 4
            QualityMark {
                anchors.verticalCenter: parent.verticalCenter
                quality: tile.message.quality
                px: Math.round(tile.px * 0.75)
            }
            Pill {
                visible: tile.video && tile.message.length > 0 && (tile.here || !tile.small)
                text: (tile.small ? "" : "▶ ") + App.clock(tile.message.length)
            }
        }
        StampPill {
            visible: tile.stamped
            anchors { right: parent.right; bottom: parent.bottom; margins: 6 }
            message: tile.message
            px: tile.px
        }
    }
}
