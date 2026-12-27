// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
import QtQuick
import Confluence

// Somebody is writing: three dots, in the bubble that what they write will have.
Rectangle {
    id: bubble
    readonly property var corners: Theme.corners(Theme.radius, Theme.drawnTails, true, true, false)
    width: dots.width + 28
    height: dots.height + 28
    color: Theme.theirs
    topLeftRadius: corners[0]
    topRightRadius: corners[1]
    bottomLeftRadius: corners[2]
    bottomRightRadius: corners[3]
    border.width: 1
    border.color: Theme.theirsEdge
    Accessible.role: Accessible.StaticText
    Accessible.name: T.of("typing…")

    Row {
        id: dots
        anchors.centerIn: parent
        spacing: 4
        Repeater {
            model: 3
            Rectangle {
                id: dot
                required property int index
                width: 7
                height: 7
                radius: 3.5
                color: Theme.onTheirs
                opacity: 0.45
                transform: Translate { id: lifted }
                // Each goes up a little after the one before. They stop by
                // themselves, should nobody say that it is over.
                SequentialAnimation {
                    running: Motion.on && bubble.visible && App.visible
                    onStopped: {
                        dot.opacity = 0.45;
                        lifted.y = 0;
                    }
                    PauseAnimation { duration: dot.index * Motion.waveLater }
                    SequentialAnimation {
                        loops: 60
                        ParallelAnimation {
                            NumberAnimation { target: lifted; property: "y"; from: 0; to: -3; duration: Motion.wave * 0.3; easing.type: Easing.InOutSine }
                            NumberAnimation { target: dot; property: "opacity"; from: 0.45; to: 1; duration: Motion.wave * 0.3; easing.type: Easing.InOutSine }
                        }
                        ParallelAnimation {
                            NumberAnimation { target: lifted; property: "y"; to: 0; duration: Motion.wave * 0.3; easing.type: Easing.InOutSine }
                            NumberAnimation { target: dot; property: "opacity"; to: 0.45; duration: Motion.wave * 0.7; easing.type: Easing.InOutSine }
                        }
                    }
                }
            }
        }
    }
    Tail {
        visible: Theme.drawnTails
        x: 1 - width
        y: bubble.height - height
        mine: false
        color: bubble.color
    }
}
