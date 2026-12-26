// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
import QtQuick
import Confluence

// The small bar beside the bubble under the pointer, with what is done most
// with a message. It is a sibling of the list of the messages, over it.
Rectangle {
    id: bar
    required property ListView messages
    // Whether there is anybody with a mouse to show it to.
    property bool allowed: true
    // The message it is about, while it is there.
    property Item row: null
    property bool reacts: false
    // It stays where it is: something that it opened is on screen.
    property bool stays: false

    // The bubble of a row as it lies on the list, which is what `Hover` counts
    // in, and the bar itself.
    function boundsOf(row): rect { return row.bubble.mapToItem(messages, 0, 0, row.bubble.width, row.bubble.height); }
    function own(): rect { return Qt.rect(x - messages.x, y - messages.y, width, height); }

    // The pointer is at a point of the list.
    function pointAt(x, y) {
        if (stays)
            return;
        if (!allowed || settles.running) {
            hide();
            return;
        }
        if (row && Hover.isAbout(boundsOf(row), own(), x, y)) {
            // What came above it may have moved it.
            lay();
            return;
        }
        hide();
        const at = messages.itemAt(x + messages.contentX, y + messages.contentY);
        if (!at || at.service || at.joined || !Hover.isAbout(boundsOf(at), Qt.rect(0, 0, 0, 0), x, y))
            return;
        reacts = Chat.menuOf(at.bubble.spoken).reacts ?? false;
        if (!reacts && !at.answers)
            return;
        row = at;
        lay();
        appear.restart();
    }
    function lay() {
        const spot = Hover.spot(boundsOf(row), row.outgoing, width, messages.width);
        x = messages.x + Math.max(0, spot.x);
        // Half of a bubble may be out of sight.
        y = messages.y + Math.max(0, Math.min(spot.y, messages.height - height));
    }
    function hide() {
        if (!stays)
            row = null;
    }
    // After a scroll the bubbles are where they will be by this time, and not
    // before: the pointer is told of first.
    function scrolled() {
        settles.restart();
        hide();
    }

    visible: row !== null
    width: buttons.width + 4
    height: Hover.height
    radius: 16
    color: Theme.card
    border.width: 1
    border.color: Theme.line
    Timer { id: settles; interval: 150 }
    NumberAnimation { id: appear; target: bar; property: "opacity"; from: 0; to: 1; duration: Motion.quick }
    component Act: IconButton {
        width: 28
        height: 28
        rim: 0
        size: 16
        // The one who writes goes on writing.
        focusPolicy: Qt.NoFocus
    }
    Row {
        id: buttons
        anchors.centerIn: parent
        spacing: 2
        Act {
            id: react
            objectName: "hover-react"
            visible: bar.reacts
            name: "emoji"
            text: T.of("React")
            onClicked: {
                const about = Chat.menuOf(bar.row.bubble.spoken);
                if (!about.reacts)
                    return;
                bar.stays = true;
                Ui.menu(react, [], undefined, { reactions: { mine: about.mine, run: emoji => { if (Acts.isHere(about)) Chat.react(about.message, emoji); } } });
            }
        }
        Act {
            objectName: "hover-reply"
            visible: bar.row?.answers ?? false
            name: "reply"
            text: T.of("Reply")
            onClicked: {
                const id = bar.row.bubble.spoken;
                bar.hide();
                Chat.replyTo(id);
            }
        }
    }
    Connections {
        target: bar.stays ? Ui.host.menus : null
        function onClosed() {
            bar.stays = false;
            bar.hide();
        }
    }
    Connections {
        target: bar.messages
        function onContentYChanged() { bar.scrolled(); }
    }
}
