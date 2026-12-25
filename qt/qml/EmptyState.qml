// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
import QtQuick
import Confluence

// What a page shows while it has nothing: a picture, what that means, and a
// line of help under it.
Column {
    id: state
    // The name of an icon, or else a picture with its own colours.
    property string icon
    property url picture
    property string title
    property string help

    spacing: 6

    component Small: Rectangle {
        property string icon
        height: width
        radius: width / 2
        color: Theme.card
        border.width: 1
        border.color: Theme.line
        Icon { anchors.centerIn: parent; name: parent.icon; size: 14; color: Theme.readable(Theme.accent, Theme.card) }
    }

    // The bubbles go a little over the edge of the circle.
    Item {
        anchors.horizontalCenter: parent.horizontalCenter
        width: 128
        height: 120
        Rectangle {
            anchors.centerIn: parent
            width: 112
            height: 112
            radius: 56
            color: Qt.alpha(Theme.accent, 0.12)
            Icon { anchors.centerIn: parent; visible: state.icon !== ""; name: state.icon; size: 48; color: Theme.accentText }
            Image { anchors.centerIn: parent; visible: state.icon === ""; source: state.picture; width: 48; height: 48; sourceSize: Qt.size(48 * Screen.devicePixelRatio, 48 * Screen.devicePixelRatio) }
        }
        Small { anchors { right: parent.right; top: parent.top } width: 28; icon: "confluence-chat-symbolic" }
        Small { anchors { left: parent.left; leftMargin: 14; bottom: parent.bottom } width: 20; icon: "confluence-sticker-symbolic" }
    }
    Item { width: 1; height: 6 }
    Txt {
        width: state.width
        text: state.title
        font.pixelSize: Theme.fontSize + 4
        font.weight: Font.Bold
        horizontalAlignment: Text.AlignHCenter
    }
    Txt {
        visible: text !== ""
        width: state.width
        text: state.help
        color: Theme.dim
        horizontalAlignment: Text.AlignHCenter
    }
}
