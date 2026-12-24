// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
import QtQuick
import QtQuick.Templates as Base
import Confluence

// Over everything else while something is loaded in the player, whichever
// conversation is on screen.
Rectangle {
    id: bar
    readonly property bool shown: Player.track !== ""
    // On its way out it keeps what it said.
    property string title
    property string times
    // The message was asked for.
    signal wanted(string account, string chat, string message)

    function take() {
        if (!shown)
            return;
        title = Player.title;
        times = Player.times;
    }
    Component.onCompleted: take()
    Connections {
        target: Player
        function onChanged() { bar.take(); }
        function onMoved() { bar.take(); }
    }

    objectName: "player-bar"
    implicitHeight: 46
    color: Theme.window
    // What is under it on its way out is not for a finger that goes to it.
    enabled: shown
    MouseArea { anchors.fill: parent }

    IconButton {
        id: play
        objectName: "bar-play"
        x: 6
        name: Player.playing ? "pause" : "play"
        text: Player.playing ? T.of("Pause") : T.of("Play")
        onClicked: Player.toggle()
    }
    Base.AbstractButton {
        objectName: "bar-title"
        anchors { left: play.right; right: time.left; rightMargin: 8 }
        height: 44
        text: bar.title
        onClicked: bar.wanted(Player.account, Player.chat, Player.message)
        background: Rectangle {
            anchors { fill: parent; topMargin: 4; bottomMargin: 4 }
            radius: 10
            color: parent.pressed ? Theme.press : parent.hovered ? Theme.hover : "transparent"
            border.width: parent.visualFocus ? 2 : 0
            border.color: Theme.accentText
        }
        contentItem: Item {
            Txt {
                anchors { left: parent.left; leftMargin: 6; right: parent.right; rightMargin: 6; verticalCenter: parent.verticalCenter }
                text: bar.title
                wrapMode: Text.NoWrap
                elide: Text.ElideRight
            }
        }
    }
    Txt {
        id: time
        objectName: "bar-time"
        anchors { right: pill.left; rightMargin: 8; verticalCenter: play.verticalCenter }
        text: bar.times
        color: Theme.dim
        font.pixelSize: Math.min(Theme.small, 16)
        font.features: ({ tnum: 1 })
        wrapMode: Text.NoWrap
    }
    SpeedPill {
        id: pill
        objectName: "bar-speed"
        anchors { right: leave.left; verticalCenter: play.verticalCenter }
    }
    IconButton {
        id: leave
        objectName: "bar-close"
        anchors { right: parent.right; rightMargin: 6 }
        name: "close"
        size: 18
        text: T.of("Close")
        onClicked: Player.stop()
    }
    Rectangle {
        anchors.bottom: parent.bottom
        width: parent.width
        height: 2
        color: Theme.line
        Rectangle {
            height: parent.height
            width: parent.width * Player.fraction
            color: Theme.accentText
        }
    }
}
