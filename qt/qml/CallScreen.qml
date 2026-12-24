// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
import QtQuick
import QtQuick.Templates as Base
import Confluence

// The call under way: who, how it goes and its controls. Only hanging up ends
// a call; a stray tap must not.
Base.Popup {
    id: screen
    readonly property bool narrow: (parent?.width ?? 0) < 700

    parent: Base.Overlay.overlay
    visible: Calls.active
    modal: true
    focus: true
    padding: 0
    closePolicy: Base.Popup.NoAutoClose
    width: !parent ? 0 : narrow ? parent.width : Math.min(Calls.seesRemote ? 760 : 440, parent.width - 48)
    height: !parent ? 0 : narrow ? parent.height : Math.min(680, parent.height - 32)
    x: Math.round(((parent?.width ?? 0) - width) / 2)
    y: Math.round(((parent?.height ?? 0) - height) / 2)
    Base.Overlay.modal: Rectangle { color: "#a0000000" }
    background: Rectangle { color: Theme.window; radius: screen.narrow ? 0 : 16 }

    onAboutToShow: Ui.cover(contentItem)
    onAboutToHide: Ui.uncover(contentItem)

    contentItem: Item {
        // Short notes stay off the controls.
        readonly property int foot: controls.height + 48
        Item {
            id: stage
            anchors { top: who.bottom; topMargin: 12; bottom: controls.top; bottomMargin: 18; left: parent.left; right: parent.right; leftMargin: 12; rightMargin: 12 }
            VideoItem { anchors.fill: parent; visible: Calls.seesRemote }
            VideoItem {
                visible: Calls.video && Calls.cameraOn && Calls.status !== "" && !Calls.ringing
                local: true
                anchors { right: parent.right; bottom: parent.bottom; margins: 10 }
                width: 112
                height: 84
                Rectangle { anchors.fill: parent; color: "transparent"; border.width: 1; border.color: "#80ffffff" }
            }
        }
        Column {
            id: who
            // In the middle until there are pictures to make room for.
            y: Calls.seesRemote ? 16 : Math.max(24, (controls.y - height) / 2 - 20)
            width: parent.width
            spacing: 10
            Avatar { visible: !Calls.seesRemote; anchors.horizontalCenter: parent.horizontalCenter; size: 104; name: Calls.name }
            Txt {
                width: parent.width - 32
                anchors.horizontalCenter: parent.horizontalCenter
                horizontalAlignment: Text.AlignHCenter
                text: Calls.name
                font.pixelSize: Theme.fontSize + (Calls.seesRemote ? 4 : 10)
                font.weight: Font.Bold
            }
            Txt { width: parent.width; horizontalAlignment: Text.AlignHCenter; text: Calls.status; color: Theme.dim }
        }
        Row {
            id: controls
            anchors { horizontalCenter: parent.horizontalCenter; bottom: parent.bottom; bottomMargin: 36 }
            spacing: 24
            component Round: IconButton { width: 64; height: 64; size: 28; filled: true; fill: checked ? Theme.text : Theme.press; ink: checked ? Theme.window : Theme.text }
            Round { visible: !Calls.ringing; objectName: "call-mute"; name: Calls.muted ? "mic-off" : "mic"; checked: Calls.muted; text: T.of("Mute"); onClicked: Calls.mute(!Calls.muted) }
            Round { visible: Calls.video; objectName: "call-camera"; name: "camera"; checked: Calls.cameraOn; text: T.of("Camera"); onClicked: Calls.camera(!Calls.cameraOn) }
            Round { visible: Calls.ringing; objectName: "call-accept"; name: "phone"; fill: Theme.success; ink: "#ffffff"; text: T.of("Accept"); onClicked: Calls.accept() }
            Round { objectName: "call-hangup"; name: "hangup"; fill: "#c01c28"; ink: "#ffffff"; text: Calls.ringing ? T.of("Decline") : T.of("Hang up"); onClicked: Calls.hangUp() }
        }
    }
}
