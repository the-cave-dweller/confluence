// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
import QtQuick
import Confluence

// Plays a voice message, or any sound, over its waveform.
Row {
    id: note
    property string path
    property var samples: []
    property real total: 0
    property color ink: Theme.text
    readonly property bool current: Player.path === path
    readonly property real length: current && Player.length > 0 ? Player.length : total

    spacing: 6
    IconButton {
        objectName: "play"
        name: note.current && Player.playing ? "pause" : "play"
        text: note.current && Player.playing ? T.of("Pause") : T.of("Play")
        filled: true
        fill: Qt.alpha(note.ink, 0.14)
        ink: note.ink
        size: 20
        onClicked: Player.toggle(note.path)
    }
    WaveformItem {
        anchors.verticalCenter: parent.verticalCenter
        width: 150
        height: 30
        samples: note.samples ?? []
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
