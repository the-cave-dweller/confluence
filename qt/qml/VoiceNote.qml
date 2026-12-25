// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
import QtQuick
import Confluence

// A voice message or an audio file: one player, whatever the state of its
// file. Only the button and the line under the bars change.
Row {
    id: note
    required property var message
    required property var holder
    // Whether the time of its message stands in it, and says anything.
    property bool stamped: true
    readonly property bool ended: stamped && stamp.says
    // Whose time that is: its own, or its album.
    property var stampOf: message
    readonly property bool voice: message.kind === "voice"
    // As the player names it.
    readonly property string name: [Chat.account, Chat.chat, message.message].join("\n")
    readonly property bool loaded: Player.track === name
    // An open file plays on after it was deleted: only when it is closed is it
    // looked for again.
    readonly property bool open: loaded && !Player.waiting
    readonly property bool playing: open && Player.playing
    readonly property bool coming: !open && (message.fileState === "waiting" || message.fileState === "downloading")
    readonly property bool broken: !open && message.fileState === "here" && Player.broken.includes(name)

    // From a part of its length.
    function play(from) { Player.play(message.message, from, holder.list ?? null); }

    spacing: 8
    Item {
        width: 44
        height: Math.max(44, middle.height)
        IconButton {
            objectName: "play"
            anchors.verticalCenter: parent.verticalCenter
            rim: 0
            name: note.coming ? "" : note.playing ? "pause" : note.open ? "play" : note.message.fileState === "failed" ? "retry" : note.broken ? "warning" : "play"
            text: note.coming ? mark.action : note.playing ? T.of("Pause") : name === "retry" || name === "warning" ? T.of("Try again") : T.of("Play")
            filled: true
            fill: note.message.outgoing ? Qt.alpha(note.holder.accent, 0.18) : Theme.accent
            ink: note.message.outgoing ? note.holder.accent : Theme.onAccent
            size: 20
            onClicked: {
                if (note.open)
                    Player.toggle();
                else if (note.coming)
                    (note.holder.list ?? Chat).touch(note.message.message);
                else
                    note.play(0);
            }
            MediaMark {
                id: mark
                visible: note.coming
                anchors.fill: parent
                view: note.message.fileState
                percent: note.message.percent
                stoppable: note.message.stoppable
                up: note.message.goesUp
                fill: "transparent"
                ink: parent.ink
            }
        }
    }
    Column {
        id: middle
        anchors.verticalCenter: parent.verticalCenter
        width: Math.max(80, Math.min(240, note.holder.room - 44 - side.width - 2 * note.spacing))
        Txt {
            objectName: "voice-file"
            visible: !note.voice && text !== ""
            width: parent.width
            text: note.message.file
            color: note.holder.ink
            font.pixelSize: note.holder.px
            font.weight: Font.DemiBold
            wrapMode: Text.NoWrap
            elide: Text.ElideMiddle
        }
        SeekLine {
            id: line
            objectName: "voice-seek"
            // Whether a tap goes to that part, playing it if it does not yet.
            readonly property bool active: note.open || (!note.broken && (note.message.fileState === "here" || note.message.fileState === "remote"))
            // Where a finger holds it.
            property real held: -1
            // The finger is gone without having let go: the system took it for
            // a gesture of its own, or the message is not shown any more.
            function lose() {
                if (held >= 0)
                    Player.letGo();
                held = -1;
            }
            Component.onDestruction: lose()
            width: parent.width
            height: 28
            plain: !note.voice
            knob: active
            seed: note.message.message
            samples: note.voice ? note.message.waveform ?? [] : []
            color: note.holder.accent
            progress: note.open ? Player.fraction : Math.max(0, held)
            MouseArea {
                id: finger
                property point from
                // The menu opened under the finger.
                property bool menu: false
                anchors { fill: parent; topMargin: -4; bottomMargin: -4 }
                enabled: line.active
                cursorShape: Qt.PointingHandCursor
                // A finger that goes up or down scrolls the messages.
                preventStealing: line.held >= 0
                onPressed: event => {
                    from = Qt.point(event.x, event.y);
                    menu = false;
                }
                onPositionChanged: event => {
                    const across = Math.abs(event.x - from.x);
                    if (menu || (line.held < 0 && (across <= 8 || across < Math.abs(event.y - from.y))))
                        return;
                    line.held = line.partAt(event.x);
                    if (note.open)
                        Player.seek(line.held, true);
                }
                onReleased: event => {
                    if (!menu && (line.held >= 0 || containsMouse)) {
                        const part = line.partAt(event.x);
                        if (note.open)
                            Player.seek(part);
                        else
                            note.play(part);
                    }
                    line.held = -1;
                }
                onCanceled: line.lose()
                onPressAndHold: {
                    if (line.held >= 0)
                        return;
                    menu = true;
                    note.holder.openMenu(mapToItem(note.holder, mouseX, mouseY), note.message.message);
                }
            }
        }
        // The time goes under it where there is no room beside it.
        Item {
            readonly property real rest: width - (dot.visible ? dot.width + 6 : 0)
            readonly property bool apart: note.ended && Math.ceil(caption.implicitWidth) + 8 + stamp.width > rest
            width: parent.width
            height: apart ? caption.height + stamp.height : Math.max(caption.height, note.ended ? stamp.height : 0)
            Txt {
                id: caption
                objectName: "voice-line"
                width: Math.min(Math.ceil(implicitWidth), parent.rest)
                text: note.broken ? T.of("Could not play the audio") : note.open ? Player.times : note.message.caption
                color: note.holder.dim
                font.pixelSize: note.holder.smallPx
                font.features: ({ tnum: 1 })
                maximumLineCount: 3
                elide: Text.ElideRight
            }
            // It was not listened to yet.
            Rectangle {
                id: dot
                objectName: "unheard"
                visible: note.message.unheard && !note.broken
                x: caption.width + 6
                y: Math.round((caption.height - height) / 2)
                width: 6
                height: 6
                radius: 3
                color: note.holder.accent
            }
            Stamp {
                id: stamp
                visible: note.ended
                anchors { right: parent.right; bottom: parent.bottom }
                message: note.stampOf
                px: note.holder.smallPx
                dim: note.holder.dim
                arrived: note.holder.arrived
                read: note.holder.wasRead
                failed: note.holder.failed
            }
        }
    }
    // Who sent it; the speed while it is loaded.
    Item {
        id: side
        anchors.verticalCenter: parent.verticalCenter
        width: 40
        height: 44
        Item {
            anchors.centerIn: parent
            width: 36
            height: 36
            opacity: note.loaded ? 0 : 1
            visible: opacity > 0
            Behavior on opacity { NumberAnimation { duration: Motion.quick } }
            Avatar {
                size: 36
                name: note.message.who
                // Of one who is alone in a chat with the user it is that of the chat.
                path: note.message.outgoing ? "" : note.message.sender !== "" ? note.message.face : Chat.avatar
            }
            Rectangle {
                visible: note.voice
                anchors { left: parent.left; bottom: parent.bottom; leftMargin: -2; bottomMargin: -2 }
                width: 16
                height: 16
                radius: 8
                color: Theme.window
                Icon { anchors.centerIn: parent; name: "mic"; size: 10; color: Theme.accentText }
            }
        }
        SpeedPill {
            anchors.centerIn: parent
            ink: note.holder.ink
            opacity: note.loaded ? 1 : 0
            visible: opacity > 0
            enabled: note.loaded
            Behavior on opacity { NumberAnimation { duration: Motion.quick } }
        }
    }
}
