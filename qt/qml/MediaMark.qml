// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
import QtQuick
import Confluence

// How it stands with the file of a message, as a round mark: what a tap does,
// and how much has come. What is around it takes the tap.
Item {
    id: mark
    property string view
    property int percent: -1
    // Whether what is on its way can be stopped, and whether it is on its way
    // out.
    property bool stoppable: Chat.stoppable
    property bool up: false
    // The icon of a file that is here.
    property string still: "play"
    // And of one that nobody has any more.
    property string lost: "gone"
    property int size: 44
    property color ink: "#ffffff"
    property color fill: "#99000000"
    readonly property bool coming: view === "waiting" || view === "downloading"
    // For screen readers: what a tap does.
    readonly property string action: view === "here" ? "" : coming ? (stoppable ? T.of("Stop") : up ? T.of("Sending") : T.of("Downloading…"))
        : view === "remote" ? T.of("Download") : T.of("Try again")

    implicitWidth: size
    implicitHeight: size

    Rectangle {
        anchors.fill: parent
        radius: width / 2
        color: mark.fill
    }
    Icon {
        anchors.centerIn: parent
        readonly property var names: ({ here: mark.still, waiting: "stop", downloading: "stop", remote: "download", failed: "retry", gone: mark.lost })
        // An older daemon stops nothing, and not every network a file that
        // leaves: it is only waited for.
        visible: !mark.coming || mark.stoppable
        name: names[mark.view] ?? ""
        size: Math.round(mark.size * 0.46)
        color: mark.ink
    }
    RingItem {
        id: ring
        visible: mark.coming
        anchors.fill: parent
        anchors.margins: 2
        color: mark.ink
        progress: mark.percent < 0 ? -1 : mark.percent / 100
        RotationAnimation on rotation {
            from: 0
            to: 360
            duration: 1000
            loops: Animation.Infinite
            running: Motion.on && ring.visible && mark.percent < 0 && App.visible
            onStopped: ring.rotation = 0
        }
    }
}
