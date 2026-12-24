// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
import QtQuick
import QtQuick.Templates as Base
import Confluence

// Short notes at the foot of the window, one after another.
Base.Popup {
    id: toaster
    property var waiting: []
    property string text

    function show(note) {
        if (opened || visible) {
            if (note !== text && waiting.indexOf(note) < 0)
                waiting.push(note);
            return;
        }
        text = note;
        open();
        timer.restart();
    }

    parent: Base.Overlay.overlay
    // Over the dialogs too.
    z: 1000
    modal: false
    focus: false
    closePolicy: Base.Popup.NoAutoClose
    padding: 0
    width: Math.min(label.implicitWidth + 36, (parent?.width ?? 0) - 32)
    height: label.height + 24
    x: Math.round(((parent?.width ?? 0) - width) / 2)
    y: (parent?.height ?? 0) - height - 84
    enter: Transition { NumberAnimation { property: "opacity"; from: 0; to: 1; duration: Motion.quick } }
    exit: Transition { NumberAnimation { property: "opacity"; from: 1; to: 0; duration: Motion.quick } }
    onClosed: {
        if (waiting.length > 0)
            show(waiting.shift());
    }
    Timer { id: timer; interval: 3000; onTriggered: toaster.close() }
    background: Rectangle { radius: 22; color: Theme.dark ? "#f0f0f0" : "#2b2b30" }
    contentItem: Item {
        Txt {
            id: label
            anchors.centerIn: parent
            width: Math.min(implicitWidth, toaster.width - 36)
            text: toaster.text
            color: Theme.dark ? "#1e1e22" : "#ffffff"
            horizontalAlignment: Text.AlignHCenter
        }
    }
}
