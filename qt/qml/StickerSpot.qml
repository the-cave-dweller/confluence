// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
import QtQuick
import QtQuick.Templates as Base
import Confluence

// A sticker in a conversation, or the place where it will be. The daemon
// fetches them all by itself; one that did not come can be asked for again.
Base.AbstractButton {
    id: spot
    required property var message
    required property var holder
    readonly property bool here: message.fileState === "here"
    readonly property bool sized: message.pictureWidth > 0 && message.pictureHeight > 0
    readonly property real limit: Math.min(holder.room, 130)
    readonly property real zoom: Math.min(1, limit / message.pictureWidth, limit / message.pictureHeight)
    // It comes by itself, unless the daemon is one that fetches nothing.
    readonly property bool awaited: message.fileState === "waiting" || message.fileState === "downloading" || (message.fileState === "remote" && Chat.stoppable)

    objectName: "sticker-spot"
    width: sized && (here || message.thumbnail !== "") ? Math.max(24, Math.round(message.pictureWidth * zoom)) : Math.min(120, holder.room)
    height: sized && (here || message.thumbnail !== "") ? Math.max(24, Math.round(message.pictureHeight * zoom)) : Math.min(120, holder.room)
    padding: 0
    Accessible.name: message.file + (here || awaited ? "" : ", " + T.of("Try again"))
    onClicked: {
        if (here)
            picture.play();
        else if (message.fileState !== "waiting" && message.fileState !== "downloading")
            Chat.touch(message.message);
    }
    onPressAndHold: holder.openMenu(Qt.point(pressX, pressY))

    contentItem: Item {
        Picture {
            objectName: "sticker-picture"
            id: picture
            anchors.fill: parent
            path: spot.here ? spot.message.path : spot.message.thumbnail
            animated: spot.here && spot.message.animated
            stands: !spot.here
        }
        Spinner { visible: !spot.here && spot.awaited; anchors.centerIn: parent }
        MediaMark {
            visible: !spot.here && !spot.awaited
            anchors.centerIn: parent
            view: spot.message.fileState
        }
    }
}
