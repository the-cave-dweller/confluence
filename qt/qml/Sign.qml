// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
import QtQuick
import Confluence

// An icon that says what a button does: another one turns in.
Item {
    id: sign
    property alias name: icon.name
    property alias size: icon.size
    property alias color: icon.color
    // The one it is made with is there from the start.
    property bool made: false

    width: size
    height: size
    Component.onCompleted: made = true
    onNameChanged: if (made && name !== "" && Motion.on) turns.restart()
    Icon { id: icon }
    ParallelAnimation {
        id: turns
        NumberAnimation { target: sign; property: "rotation"; from: -35; to: 0; duration: Motion.quick; easing.type: Easing.OutCubic }
        NumberAnimation { target: sign; property: "scale"; from: 0.6; to: 1; duration: Motion.quick; easing.type: Easing.OutCubic }
        NumberAnimation { target: sign; property: "opacity"; from: 0; to: 1; duration: Motion.quick }
    }
}
