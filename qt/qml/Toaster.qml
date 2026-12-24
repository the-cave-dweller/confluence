// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
import QtQuick
import QtQuick.Templates as Base
import Confluence

// Short notes, one after another, at the foot of what the user looks at: the
// dialog on top, the messages above the composer, or else the window. What
// has something of its own at the foot says how high it is, as `foot`.
Base.Popup {
    id: toaster
    objectName: "toaster"
    property var waiting: []
    property string text

    // `brief`: for what the user already knows and only wants confirmed.
    function show(note, brief) {
        if (opened || visible) {
            if (note !== text && !waiting.some(other => other.note === note))
                waiting.push({ note: note, brief: brief });
            return;
        }
        text = note;
        timer.interval = brief ? 2000 : 3000;
        open();
        timer.restart();
    }

    parent: Ui.surface ?? Base.Overlay.overlay
    // Over the dialogs too.
    z: 1000
    modal: false
    focus: false
    closePolicy: Base.Popup.NoAutoClose
    padding: 0
    width: Math.min(label.implicitWidth + 36, (parent?.width ?? 0) - 32)
    height: label.height + 24
    x: Math.round(((parent?.width ?? 0) - width) / 2)
    y: (parent?.height ?? 0) - height - 14 - (parent?.foot ?? 0)
    enter: Transition { NumberAnimation { property: "opacity"; from: 0; to: 1; duration: Motion.quick } }
    exit: Transition { NumberAnimation { property: "opacity"; from: 1; to: 0; duration: Motion.quick } }
    onClosed: {
        if (waiting.length > 0) {
            const next = waiting.shift();
            show(next.note, next.brief);
        }
    }
    Timer { id: timer; onTriggered: toaster.close() }
    background: Rectangle { radius: 22; color: Theme.dark ? "#f0f0f0" : "#2b2b30" }
    contentItem: Item {
        objectName: "toast"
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
