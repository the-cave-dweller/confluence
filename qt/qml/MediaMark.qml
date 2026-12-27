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
    // Whether it has an icon. Without one that is of the button around it.
    property bool signed: true
    property int size: 44
    property color ink: "#ffffff"
    property color fill: "#99000000"
    function isComing(how) { return how === "waiting" || how === "downloading"; }
    readonly property bool coming: isComing(view)
    // How it is shown. What is here in no time was never said to be on its way,
    // unless it was when this was made: it would only flash.
    property string look
    readonly property bool turns: isComing(look)
    function show() {
        look = view;
        patience.stop();
    }
    onViewChanged: {
        if (!isComing(view) || turns)
            show();
        else if (!patience.running)
            patience.restart();
    }
    Component.onCompleted: show()
    Timer { id: patience; interval: Motion.patience; onTriggered: mark.show() }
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
    Sign {
        anchors.centerIn: parent
        readonly property var names: ({ here: mark.still, waiting: "stop", downloading: "stop", remote: "download", failed: "retry", gone: mark.lost })
        // An older daemon stops nothing, and not every network a file that
        // leaves: it is only waited for.
        visible: mark.signed && (!mark.turns || mark.stoppable)
        name: names[mark.look] ?? ""
        size: Math.round(mark.size * 0.46)
        color: mark.ink
    }
    RingItem {
        id: ring
        visible: mark.turns
        anchors.fill: parent
        anchors.margins: 2
        color: mark.ink
        // How much came. It gets there evenly when it goes on from some of it.
        readonly property real part: mark.percent < 0 ? -1 : mark.percent / 100
        onPartChanged: {
            grows.stop();
            if (Motion.on && visible && progress >= 0 && part > progress) {
                grows.from = progress;
                grows.to = part;
                grows.start();
            } else {
                progress = part;
            }
        }
        Component.onCompleted: progress = part
        NumberAnimation { id: grows; target: ring; property: "progress"; duration: Motion.normal; easing.type: Easing.OutCubic }
        RotationAnimation on rotation {
            from: 0
            to: 360
            duration: Motion.turn
            loops: Animation.Infinite
            running: Motion.on && ring.visible && mark.percent < 0 && App.visible
            onStopped: ring.rotation = 0
        }
    }
}
