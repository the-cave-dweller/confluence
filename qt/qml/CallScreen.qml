// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
import QtQuick
import QtQuick.Templates as Base
import Confluence

// The call under way: who, how it goes and its controls. A stray tap neither
// ends a call nor takes its screen away: that is for the buttons.
Base.Popup {
    id: screen
    readonly property bool narrow: (parent?.width ?? 0) < 700
    // The menu of the cameras is open.
    property bool choosing: false

    // Which camera, and how its pictures are turned. It belongs to the button
    // that goes to another one, and to that of the camera where there is none.
    function showCameras(button, several) {
        if (several !== Calls.cameras.length > 1)
            return;
        const entries = !several ? [] : Calls.cameras.map(camera => ({
            text: camera.name, icon: "camera", checked: camera.id === Calls.camera, run: () => Calls.choose(camera.id)
        }));
        // It stays there: half a turn takes two.
        if (Calls.camera)
            entries.push({ text: T.of("Rotate picture"), icon: "rotate", stays: true, run: () => Calls.rotate() });
        if (entries.length === 0)
            return;
        Ui.menu(button, entries, undefined, { sheet: true });
        choosing = true;
    }

    parent: Base.Overlay.overlay
    visible: Calls.shown
    modal: true
    focus: true
    padding: 0
    closePolicy: Base.Popup.NoAutoClose
    width: !parent ? 0 : narrow ? parent.width : Math.min(Calls.seesRemote ? 760 : 440, parent.width - 48)
    height: !parent ? 0 : narrow ? parent.height : Math.min(680, parent.height - 32)
    x: Math.round(((parent?.width ?? 0) - width) / 2)
    y: Math.round(((parent?.height ?? 0) - height) / 2)
    Base.Overlay.modal: Rectangle { color: "#a0000000" }
    background: Rectangle {
        radius: screen.narrow ? 0 : 16
        gradient: Gradient {
            GradientStop { position: 0; color: Qt.tint(Theme.window, Qt.alpha(Theme.accent, 0.35)) }
            GradientStop { position: 0.7; color: Theme.window }
        }
    }

    onAboutToShow: Ui.cover(contentItem)
    onAboutToHide: Ui.uncover(contentItem)

    Connections {
        target: Calls
        function onChanged() {
            if (screen.choosing && !(Calls.shown && Calls.phase === "going"))
                Ui.host.menus.close();
        }
    }
    Connections {
        target: Ui.host?.menus ?? null
        function onClosed() { screen.choosing = false; }
    }

    // Half of a breath of a ring.
    component Breath: ParallelAnimation {
        id: breath
        required property Item ring
        required property real opacity
        required property real scale
        NumberAnimation { target: breath.ring; property: "opacity"; to: breath.opacity; duration: Motion.breath / 2; easing.type: Easing.InOutSine }
        NumberAnimation { target: breath.ring; property: "scale"; to: breath.scale; duration: Motion.breath / 2; easing.type: Easing.InOutSine }
    }
    // Around the picture of who it is with. They breathe while it rings, the
    // outer one a little later.
    component Ring: Rectangle {
        id: circle
        property real across
        property int later: 0
        anchors.centerIn: parent
        width: Math.round(across)
        height: width
        radius: width / 2
        SequentialAnimation {
            running: Motion.on && Calls.pulses && screen.visible && App.visible
            onStopped: circle.opacity = circle.scale = 1
            PauseAnimation { duration: circle.later }
            SequentialAnimation {
                loops: Animation.Infinite
                Breath { ring: circle; opacity: 0.35; scale: 1.08 }
                Breath { ring: circle; opacity: 1; scale: 1 }
            }
        }
    }

    // A round button with what it does written under it.
    component Act: Column {
        id: act
        // Its name for tests, and for screen readers and tips where that is
        // not the caption.
        property string mark
        property string hint: caption
        property string caption
        property string name
        property int side: 64
        // A switch that is on, or something that was turned off.
        property bool lit: false
        property color fill: lit ? Theme.text : Theme.press
        property color ink: lit ? Theme.window : Theme.text
        // Whether a long press, or the other button of a mouse, does something
        // else than a tap.
        property bool holds: false
        signal clicked()
        signal held()
        width: side
        spacing: 6
        IconButton {
            id: round
            objectName: act.mark
            width: act.side
            height: act.side
            rim: 0
            size: Math.round(act.side * 0.42)
            name: act.name
            text: act.hint
            filled: true
            fill: act.fill
            ink: act.ink
            onClicked: act.clicked()
            // A button that hears of long presses takes them for no tap.
            Component.onCompleted: if (act.holds) round.pressAndHold.connect(act.held)
            OtherTap {
                enabled: act.holds
                onTapped: act.held()
            }
        }
        Txt {
            visible: text !== ""
            anchors.horizontalCenter: parent.horizontalCenter
            text: act.caption
            font.pixelSize: Math.min(Theme.small, 14)
            wrapMode: Text.NoWrap
            Accessible.ignored: true
        }
    }

    contentItem: Item {
        // Short notes stay off the controls.
        readonly property int foot: height - below.y

        // The way back, as of any screen.
        Shortcut {
            sequences: ["Back", "Esc"]
            enabled: screen.visible && Calls.phase !== "ringing"
            onActivated: Calls.leave()
        }

        Item {
            id: top
            width: parent.width
            height: 56
            IconButton {
                objectName: "call-leave"
                visible: Calls.phase === "going"
                x: 6
                y: 6
                name: "down"
                text: T.of("Back")
                onClicked: Calls.leave()
            }
            Row {
                visible: Calls.networkName !== ""
                anchors { right: parent.right; rightMargin: 18; verticalCenter: parent.verticalCenter }
                spacing: 6
                Icon {
                    anchors.verticalCenter: parent.verticalCenter
                    name: Calls.networkIcon
                    size: 16
                    color: Theme.dim
                }
                Txt {
                    objectName: "call-network"
                    anchors.verticalCenter: parent.verticalCenter
                    width: Math.min(implicitWidth, top.width - 100)
                    text: Calls.networkName
                    color: Theme.dim
                    wrapMode: Text.NoWrap
                    elide: Text.ElideRight
                }
            }
        }

        Column {
            id: who
            // In the middle until there are pictures to make room for.
            y: Calls.seesRemote ? top.height - 8 : Math.max(top.height, top.height + (below.y - top.height - height) / 2 - 12)
            width: parent.width
            spacing: 8
            Item {
                id: portrait
                // The outer ring takes the room there is.
                readonly property real part: Math.max(0.35, Math.min(1, (below.y - top.height - words.height - 24) / 208))
                visible: !Calls.seesRemote
                anchors.horizontalCenter: parent.horizontalCenter
                width: 208 * part
                height: width
                Ring { objectName: "call-ring"; later: Motion.breathLater; across: 208 * portrait.part; color: Qt.alpha(Theme.accent, 0.06) }
                Ring { objectName: "call-ring"; across: 168 * portrait.part; color: Qt.alpha(Theme.accent, 0.12) }
                Avatar { objectName: "call-face"; anchors.centerIn: parent; size: Math.round(128 * portrait.part); name: Calls.name; path: Calls.face }
            }
            Column {
                id: words
                width: parent.width
                spacing: 4
                Txt {
                    width: parent.width - 36
                    anchors.horizontalCenter: parent.horizontalCenter
                    horizontalAlignment: Text.AlignHCenter
                    text: Calls.name
                    font.pixelSize: Theme.fontSize + (Calls.seesRemote ? 4 : 10)
                    font.weight: Font.Bold
                    maximumLineCount: 2
                    elide: Text.ElideRight
                }
                Txt {
                    id: status
                    // Another state comes in; its length a second later does not.
                    property string before
                    onTextChanged: {
                        if (before !== "" && !(/^\d/.test(before) && /^\d/.test(status.text)))
                            stated.run();
                        before = status.text;
                    }
                    Fade { id: stated; target: status }
                    objectName: "call-status"
                    width: parent.width - 36
                    anchors.horizontalCenter: parent.horizontalCenter
                    horizontalAlignment: Text.AlignHCenter
                    text: Calls.status
                    color: Theme.dim
                    font.features: ({ tnum: 1 })
                }
                // Its place is kept: nothing moves when it comes.
                TextButton {
                    objectName: "call-again"
                    visible: Calls.again || !Calls.seesRemote
                    anchors.horizontalCenter: parent.horizontalCenter
                    plain: true
                    opacity: Calls.again ? 1 : 0
                    enabled: Calls.again
                    text: T.of("Call again")
                    onClicked: Calls.callAgain()
                }
            }
        }

        Item {
            id: stage
            anchors { top: who.bottom; topMargin: 8; bottom: below.top; left: parent.left; right: parent.right; leftMargin: 12; rightMargin: 12 }
            VideoItem {
                id: remote
                readonly property bool comes: Calls.seesRemote
                onComesChanged: if (comes) pictured.run()
                objectName: "call-remote"
                anchors.fill: parent
                visible: comes
                radius: 12
                Fade { id: pictured; target: remote }
            }
        }
        VideoItem {
            objectName: "call-own"
            visible: Calls.seesOwn
            local: true
            anchors { right: stage.right; bottom: stage.bottom; rightMargin: 12; bottomMargin: 12 }
            width: upright ? 96 : 128
            height: upright ? 128 : 96
            radius: 12
            // Dark pictures over dark ones.
            Rectangle { anchors.fill: parent; radius: 12; color: "transparent"; border.width: 1; border.color: "#4dffffff" }
        }

        Item {
            id: below
            anchors { left: parent.left; right: parent.right; bottom: parent.bottom }
            height: Calls.phase === "ringing" ? 72 + 76 : 64 + 68

            Row {
                id: controls
                readonly property bool camera: Calls.video
                readonly property bool speaker: Calls.hasSpeaker
                readonly property int large: 2 + (camera ? 1 : 0) + (speaker ? 1 : 0)
                readonly property int between: large + (Calls.canFlip ? 1 : 0) - 1
                // As large as they fit, on the narrowest window too.
                readonly property int side: Math.min(64, Math.floor((screen.width - 16 - (Calls.canFlip ? 48 : 0) - between * spacing) / large))
                visible: Calls.phase === "going"
                anchors.horizontalCenter: parent.horizontalCenter
                y: 18
                spacing: [28, 24, 14, 6][between - 1]
                Act {
                    mark: "call-mute"
                    side: controls.side
                    name: Calls.muted ? "mic-off" : "mic"
                    lit: Calls.muted
                    caption: T.of("Mute")
                    hint: Calls.muted ? T.of("Turn the microphone on") : T.of("Mute")
                    onClicked: Calls.mute(!Calls.muted)
                }
                Act {
                    id: eye
                    mark: "call-camera"
                    side: controls.side
                    visible: controls.camera
                    name: Calls.cameraOn ? "camera" : "camera-off"
                    lit: !Calls.cameraOn
                    caption: T.of("Camera")
                    holds: true
                    onClicked: Calls.turnCamera(!Calls.cameraOn)
                    onHeld: screen.showCameras(eye, false)
                }
                Act {
                    id: flip
                    mark: "call-flip"
                    visible: Calls.canFlip
                    enabled: Calls.mayFlip
                    topPadding: 8
                    side: 48
                    name: "camera-switch"
                    hint: T.of("Switch camera")
                    holds: true
                    onClicked: Calls.flip()
                    onHeld: screen.showCameras(flip, true)
                }
                Act {
                    mark: "call-speaker"
                    side: controls.side
                    visible: controls.speaker
                    name: "sound"
                    lit: Calls.speakerOn
                    caption: T.of("Speaker")
                    onClicked: Calls.turnSpeaker(!Calls.speakerOn)
                }
                Act {
                    mark: "call-hangup"
                    side: controls.side
                    name: "hangup"
                    fill: "#c01c28"
                    ink: "#ffffff"
                    caption: T.of("Hang up")
                    onClicked: Calls.hangUp()
                }
            }

            // Far from one another, so that neither is hit for the other.
            Act {
                mark: "call-decline"
                visible: Calls.phase === "ringing"
                x: 40
                y: 18
                side: 72
                name: "hangup"
                fill: "#c01c28"
                ink: "#ffffff"
                caption: T.of("Decline")
                onClicked: Calls.hangUp()
            }
            Act {
                mark: "call-accept"
                visible: Calls.phase === "ringing"
                x: parent.width - width - 40
                y: 18
                side: 72
                name: "phone"
                fill: Theme.success
                ink: "#ffffff"
                caption: T.of("Accept")
                onClicked: Calls.accept()
            }

            Act {
                mark: "call-close"
                visible: Calls.phase === "over"
                anchors.horizontalCenter: parent.horizontalCenter
                y: 18
                name: "close"
                caption: T.of("Close")
                onClicked: Calls.hangUp()
            }
        }
    }
}
