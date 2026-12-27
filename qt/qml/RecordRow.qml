// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
import QtQuick
import Confluence

// A voice message in the place of the text: what a finger that holds the
// microphone can do, or the buttons for one that goes on by itself, rests or is
// over. It is sent with the button beside it.
Item {
    id: row
    // What there was last while it goes away.
    readonly property string look: Recorder.look || look
    // The microphone is open.
    readonly property bool open: Recorder.look === "held" || Recorder.look === "runs"
    readonly property bool held: look === "held"
    // Only what rests can be heard.
    readonly property bool heard: look === "paused" || look === "kept"
    readonly property bool listening: heard && Player.take && Player.playing
    signal discarded()

    height: 44

    IconButton {
        id: discard
        objectName: "record-discard"
        visible: !row.held
        name: "trash"
        text: T.of("Discard recording")
        onClicked: row.discarded()
    }
    IconButton {
        id: listen
        objectName: "record-listen"
        anchors.left: discard.right
        visible: row.heard
        name: row.listening ? "pause" : "play"
        text: row.listening ? T.of("Pause") : T.of("Listen before sending")
        onClicked: {
            if (Player.take)
                Player.toggle();
            else
                Player.listen();
        }
    }
    // It tells of a microphone that is open.
    Rectangle {
        id: dot
        objectName: "record-dot"
        // Without a button there the row begins further in.
        anchors { left: row.held ? parent.left : discard.right; leftMargin: row.held ? 14 : 4; verticalCenter: parent.verticalCenter }
        visible: !row.heard
        width: 8
        height: 8
        radius: 4
        color: Theme.error
        SequentialAnimation on opacity {
            loops: Animation.Infinite
            running: Motion.on && row.open && row.visible && App.visible
            onStopped: dot.opacity = 1
            NumberAnimation { to: 0.25; duration: Motion.beat / 2; easing.type: Easing.InOutSine }
            NumberAnimation { to: 1; duration: Motion.beat / 2; easing.type: Easing.InOutSine }
        }
    }
    Txt {
        id: time
        objectName: "record-time"
        anchors { left: row.heard ? listen.right : dot.right; leftMargin: row.heard ? 4 : 8; verticalCenter: parent.verticalCenter }
        text: Recorder.look === "" ? text : App.clock(row.heard && Player.take ? Player.position : Recorder.elapsed)
        // The figures are all as wide, so that nothing beside them moves.
        font.features: ({ tnum: 1 })
        wrapMode: Text.NoWrap
    }
    // The last forty tenths of a second where there is room, and a few on a small
    // phone: the words beside them are not to be cut for bars. Or all of what was
    // recorded, to go to any part of it.
    readonly property real begins: time.x + time.width + 8
    readonly property real most: (held ? hint.x : turn.visible ? turn.x : width - 4) - 8 - begins
    SeekBars {
        id: bars
        objectName: "record-bars"
        x: row.begins
        anchors.verticalCenter: parent.verticalCenter
        width: Math.max(18, Math.min(198, row.most))
        color: Theme.readable(Theme.accent, Theme.card)
        live: !row.heard
        active: row.heard
        loaded: row.heard && Player.take
        samples: Recorder.look === "" ? samples : row.heard ? Recorder.waveform : Recorder.levels
        seed: "recording"
        onAsked: part => Player.listen(part)
        // Each tenth of a second comes in evenly until the next one is there.
        property int counted: 0
        function count() {
            const more = Recorder.counted - counted;
            counted = Recorder.counted;
            // All of them are back at once when it goes on after a pause.
            if (more > 0 && moves.running)
                lag = more > 3 ? 0 : Math.min(3, lag + more);
        }
        Connections {
            target: Recorder
            function onTicked() { bars.count(); }
        }
        FrameAnimation {
            id: moves
            running: Motion.on && row.open && row.visible && App.visible
            onRunningChanged: if (!running) bars.lag = 0
            onTriggered: if (bars.lag > 0) bars.lag = Math.max(0, bars.lag - frameTime * 1000 / Recorder.step)
        }
    }
    Item {
        id: hint
        objectName: "record-hint"
        visible: row.held
        // How it is thrown away goes out of sight as the finger comes near that.
        opacity: Recorder.hint
        width: Math.min(words.implicitWidth + 22, row.width - row.begins - 18 - 8 - 6)
        height: parent.height
        anchors { right: parent.right; rightMargin: 6 }
        Icon { anchors.verticalCenter: parent.verticalCenter; name: "back"; size: 18; color: Theme.dim }
        Txt {
            id: words
            objectName: "record-hint-words"
            x: 20
            width: parent.width - x
            anchors.verticalCenter: parent.verticalCenter
            text: T.of("Slide to cancel")
            color: Theme.dim
            wrapMode: Text.NoWrap
            elide: Text.ElideRight
        }
    }
    IconButton {
        id: turn
        objectName: "record-turn"
        readonly property bool rests: row.look === "paused"
        anchors.right: parent.right
        visible: rests || row.look === "runs"
        name: rests ? "mic" : "pause"
        color: rests ? Theme.error : Theme.text
        text: rests ? T.of("Resume recording") : T.of("Pause recording")
        onClicked: {
            if (rests) {
                Player.pause();
                Recorder.resume();
            } else {
                Recorder.pause();
            }
        }
    }
}
