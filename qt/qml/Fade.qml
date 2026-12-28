// SPDX-License-Identifier: MIT
import QtQuick
import Confluence

// Its target comes in from nothing when `run()` is called. What is seen without
// it is the end of it.
NumberAnimation {
    property: "opacity"
    from: 0
    to: 1
    duration: Motion.quick
    function run() { if (Motion.on) restart(); }
}
