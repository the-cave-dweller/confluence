// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
import QtQuick
import QtQuick.Templates as Base
import Confluence

// Over everything else while there is a call and the user is elsewhere. On a
// wide window the screen of the call is a card, and this is there as well.
Rectangle {
    id: bar
    property bool narrow: false
    readonly property bool shown: Calls.phase === "going" && (!Calls.shown || !narrow)
    readonly property color ink: "#ffffff"
    // On its way out it keeps what it said.
    property string said
    function take() {
        if (shown)
            said = T.fill2("Call with {} · {}", Calls.name, Calls.status);
    }
    onShownChanged: take()
    Connections {
        target: Calls
        function onChanged() { bar.take(); }
    }

    objectName: "call-bar"
    implicitHeight: 46
    // As dark as white words need it.
    color: Qt.darker(Theme.success, 1.25)
    enabled: shown
    MouseArea { anchors.fill: parent }

    Base.AbstractButton {
        objectName: "call-back"
        anchors { left: parent.left; leftMargin: 6; right: mute.left }
        height: parent.height
        text: bar.said
        onClicked: Calls.comeBack()
        background: Rectangle {
            anchors { fill: parent; topMargin: 4; bottomMargin: 4 }
            radius: 10
            color: parent.pressed ? "#33000000" : parent.hovered ? "#1a000000" : "transparent"
            border.width: parent.visualFocus ? 2 : 0
            border.color: bar.ink
        }
        contentItem: Item {
            Txt {
                anchors { left: parent.left; leftMargin: 8; right: parent.right; rightMargin: 8; verticalCenter: parent.verticalCenter }
                text: bar.said
                color: bar.ink
                font.features: ({ tnum: 1 })
                wrapMode: Text.NoWrap
                elide: Text.ElideRight
            }
        }
    }
    IconButton {
        id: mute
        objectName: "call-bar-mute"
        anchors { right: end.left; verticalCenter: parent.verticalCenter }
        name: Calls.muted ? "mic-off" : "mic"
        text: Calls.muted ? T.of("Turn the microphone on") : T.of("Mute")
        color: bar.ink
        onClicked: Calls.mute(!Calls.muted)
    }
    IconButton {
        id: end
        objectName: "call-bar-hangup"
        anchors { right: parent.right; rightMargin: 6; verticalCenter: parent.verticalCenter }
        name: "hangup"
        text: T.of("Hang up")
        color: bar.ink
        onClicked: Calls.hangUp()
    }
}
