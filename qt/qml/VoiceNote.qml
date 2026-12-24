// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
import QtQuick
import Confluence

// A voice message, or any sound, over its waveform. While its file is not here
// the button asks for it, and what is under the bars says how that goes.
Column {
    id: note
    required property var message
    required property var holder
    readonly property color ink: holder.ink
    readonly property bool current: message.path !== "" && Player.path === message.path
    // One that is loaded stays as it is, whatever happens to its file.
    readonly property bool here: message.fileState === "here" || current
    readonly property bool playing: current && Player.playing
    readonly property real length: current && Player.length > 0 ? Player.length : message.length

    spacing: 2
    Txt {
        id: title
        visible: note.message.kind === "audio"
        width: Math.min(implicitWidth, row.width)
        text: note.message.file
        color: note.ink
        font.pixelSize: note.holder.smallPx
        font.weight: Font.DemiBold
        wrapMode: Text.NoWrap
        elide: Text.ElideMiddle
    }
    Row {
        id: row
        spacing: 6
        IconButton {
            objectName: "play"
            width: 44
            height: 44
            name: note.here ? (note.playing ? "pause" : "play") : ""
            text: note.here ? (note.playing ? T.of("Pause") : T.of("Play")) : mark.action
            filled: note.here
            fill: Qt.alpha(note.ink, 0.14)
            ink: note.ink
            size: 20
            onClicked: {
                if (!note.here) {
                    Chat.touch(note.message.message);
                    return;
                }
                if (!note.playing)
                    Chat.use(note.message.message);
                Player.toggle(note.message.path);
            }
            MediaMark {
                id: mark
                visible: !note.here
                anchors.centerIn: parent
                size: 40
                view: note.message.fileState
                percent: note.message.percent
                fill: Qt.alpha(note.ink, 0.14)
                ink: note.ink
            }
        }
        WaveformItem {
            anchors.verticalCenter: parent.verticalCenter
            // Less where a bubble has less room.
            width: Math.min(150, note.holder.room - 44 - 38 - 2 * row.spacing)
            height: 30
            samples: note.message.waveform ?? []
            color: note.ink
            progress: note.current && note.length > 0 ? Player.position / note.length : 0
        }
        Txt {
            anchors.verticalCenter: parent.verticalCenter
            width: 38
            text: App.clock(note.current && Player.position > 0 ? Player.position : note.length)
            color: note.ink
            font.pixelSize: Theme.small
            horizontalAlignment: Text.AlignRight
            wrapMode: Text.NoWrap
        }
    }
    Txt {
        objectName: "voice-line"
        visible: !note.here && text !== ""
        x: 50
        width: Math.min(implicitWidth, row.width - x)
        text: note.message.note
        color: note.holder.dim
        font.pixelSize: note.holder.smallPx
        wrapMode: Text.NoWrap
        elide: Text.ElideRight
    }
}
