// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
import QtQuick
import Confluence

// A bubble comes in when `run()` is called: up from where it was written, a
// little smaller at first. Its place in the list is what it is from the start.
ParallelAnimation {
    id: arrival
    required property Item target
    // What moves it, which stands still at zero.
    required property Translate by
    function run() { if (Motion.on) restart(); }
    NumberAnimation { target: arrival.by; property: "y"; from: 14; to: 0; duration: Motion.normal; easing.type: Easing.OutCubic }
    NumberAnimation { target: arrival.target; property: "scale"; from: 0.94; to: 1; duration: Motion.normal; easing.type: Easing.OutCubic }
    NumberAnimation { target: arrival.target; property: "opacity"; from: 0; to: 1; duration: Motion.normal; easing.type: Easing.OutCubic }
}
