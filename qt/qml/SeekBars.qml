// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
import QtQuick
import Confluence

// How far a sound is, and a finger or a mouse goes to any part of it.
SeekLine {
    id: line
    // It is the one in the player, which follows the finger.
    property bool loaded: false
    // Whether a tap goes to that part, playing it if it does not yet.
    property bool active: true
    property bool hasMenu: false
    // Where a finger holds it.
    property real held: -1
    // One that is not in the player is to be played from a part of it.
    signal asked(real part)
    signal menuAsked(point at)

    // The finger is gone without having let go: the system took it for a gesture
    // of its own, or the line is not shown any more.
    function lose() {
        if (held >= 0)
            Player.letGo();
        held = -1;
    }
    Component.onDestruction: lose()

    height: 28
    knob: active
    progress: loaded ? Player.fraction : Math.max(0, held)
    MouseArea {
        id: finger
        property point from
        // The menu opened under the finger.
        property bool menu: false
        anchors { fill: parent; topMargin: -4; bottomMargin: -4 }
        enabled: line.active
        cursorShape: Qt.PointingHandCursor
        // A finger that goes up or down scrolls the messages.
        preventStealing: line.held >= 0
        onPressed: event => {
            from = Qt.point(event.x, event.y);
            menu = false;
        }
        onPositionChanged: event => {
            const across = Math.abs(event.x - from.x);
            if (menu || (line.held < 0 && (across <= 8 || across < Math.abs(event.y - from.y))))
                return;
            line.held = line.partAt(event.x);
            if (line.loaded)
                Player.seek(line.held, true);
        }
        onReleased: event => {
            if (!menu && (line.held >= 0 || containsMouse)) {
                const part = line.partAt(event.x);
                if (line.loaded)
                    Player.seek(part);
                else
                    line.asked(part);
            }
            line.held = -1;
        }
        onCanceled: line.lose()
        onPressAndHold: {
            if (line.held >= 0 || !line.hasMenu)
                return;
            menu = true;
            line.menuAsked(Qt.point(mouseX, mouseY));
        }
    }
}
