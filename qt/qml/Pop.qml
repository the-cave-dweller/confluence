// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
import QtQuick
import Confluence

// Makes its target pop when `run()` is called: something small that is new, or
// says another number. At rest it touches nothing.
ParallelAnimation {
    id: pop
    required property Item target
    function run() { if (Motion.on) restart(); }
    NumberAnimation { target: pop.target; property: "scale"; from: 0.6; to: 1; duration: Motion.normal; easing.type: Easing.OutBack }
    NumberAnimation { target: pop.target; property: "opacity"; from: 0.3; to: 1; duration: Motion.normal }
}
