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
    // What can be done about it, {text, run}: to take it back, or to try once
    // more. Null when nothing can.
    property var offer: null

    // `brief`: for what the user already knows and only wants confirmed.
    // `about`: what can be done about it, and only the last one with that is
    // there: two may say the same of different things, and what is done has to
    // be about what happened last.
    function show(note, brief, about) {
        if ((opened || visible) && !(about && offer)) {
            if (about)
                waiting = waiting.filter(other => !other.about);
            else if ((!offer && note === text) || waiting.some(other => !other.about && other.note === note))
                return;
            waiting.push({ note: note, brief: brief, about: about });
            return;
        }
        text = note;
        offer = about ?? null;
        timer.interval = offer ? 5000 : brief ? 2000 : 3000;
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
    readonly property real beside: offer ? act.width + 4 : 18
    width: Math.min(label.implicitWidth + 18 + beside, (parent?.width ?? 0) - 32)
    height: Math.max(label.height + 24, offer ? 48 : 0)
    x: Math.round(((parent?.width ?? 0) - width) / 2)
    y: (parent?.height ?? 0) - height - 14 - (parent?.foot ?? 0)
    enter: Transition { NumberAnimation { property: "opacity"; from: 0; to: 1; duration: Motion.quick } }
    exit: Transition { NumberAnimation { property: "opacity"; from: 1; to: 0; duration: Motion.quick } }
    onClosed: {
        if (waiting.length > 0) {
            const next = waiting.shift();
            show(next.note, next.brief, next.about);
        }
    }
    Timer { id: timer; onTriggered: toaster.close() }
    background: Rectangle { radius: 22; color: Theme.dark ? "#f0f0f0" : "#2b2b30" }
    contentItem: Item {
        objectName: "toast"
        Txt {
            id: label
            anchors { left: parent.left; leftMargin: 18; verticalCenter: parent.verticalCenter }
            width: Math.min(implicitWidth, toaster.width - 18 - toaster.beside)
            text: toaster.text
            color: Theme.dark ? "#1e1e22" : "#ffffff"
            horizontalAlignment: Text.AlignHCenter
        }
        Base.AbstractButton {
            id: act
            objectName: "toast-act"
            visible: toaster.offer !== null
            anchors { right: parent.right; rightMargin: 4; verticalCenter: parent.verticalCenter }
            width: Math.max(64, words.implicitWidth)
            height: 44
            text: toaster.offer?.text ?? ""
            Accessible.name: text
            background: Rectangle {
                radius: 20
                visible: act.pressed || act.hovered || act.visualFocus
                color: Qt.alpha(label.color, act.pressed ? 0.25 : 0.12)
            }
            contentItem: Txt {
                id: words
                leftPadding: 14
                rightPadding: 14
                text: act.text
                // On the color of the note, which is that of the other look.
                color: Theme.readable(Theme.accent, toaster.background.color)
                font.weight: Font.DemiBold
                horizontalAlignment: Text.AlignHCenter
                verticalAlignment: Text.AlignVCenter
                wrapMode: Text.NoWrap
            }
            onClicked: {
                const run = toaster.offer.run;
                toaster.close();
                run();
            }
        }
    }
}
