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
    swell: Motion.on && active && finger.pressed ? 1 : 0
    Behavior on swell { NumberAnimation { duration: Motion.quick } }
    // Between two reports of the player it goes on evenly, for the one that
    // plays only and while somebody sees it.
    readonly property bool flows: loaded && Player.playing && !Player.waiting && held < 0 && visible && Motion.on && App.visible
    property real reached: 0
    onFlowsChanged: if (flows) reached = Player.fraction
    progress: flows ? reached : loaded ? Player.fraction : Math.max(0, held)
    FrameAnimation {
        property real since: 0
        running: line.flows
        onRunningChanged: since = 0
        onTriggered: {
            since += frameTime * 1000;
            const now = Player.reached(line.reached);
            if (!Player.isDue(line.reached, now, line.width, since))
                return;
            line.reached = now;
            since = 0;
        }
    }
    // It ends: what was filled goes, and the bars come in empty.
    property real before: 0
    onProgressChanged: if (loaded && progress > 0) before = progress
    onLoadedChanged: {
        if (!loaded && before > 0 && held < 0)
            rest.run();
        before = 0;
    }
    Fade { id: rest; target: line }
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
