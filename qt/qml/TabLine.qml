// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
import QtQuick
import Confluence

// Buttons in a line that scrolls sideways when they do not fit. The one that
// is chosen is brought into view.
Item {
    id: line
    default property alias buttons: row.data
    // What is chosen, by the `key` of its button.
    property string chosen
    // Whether all of it is in sight.
    readonly property bool still: row.width <= width
    // How much of its neighbours stays in sight beside it.
    readonly property int beside: 28
    // The buttons that have to be in sight wherever the line is, in their
    // order: those that would be beyond its end are kept there, over the
    // others. They ask for their `shift`.
    property var kept: []
    readonly property real keptWidth: kept.reduce((all, one) => all + one.width, 0)
    // Whether the user moved it since then: it stays there.
    property bool moved: false

    function shift(button) {
        const at = kept.indexOf(button);
        if (at < 0)
            return 0;
        const after = kept.slice(at).reduce((all, one) => all + one.width, 0);
        return Math.min(0, view.contentX + width - after - button.x);
    }
    function reveal() {
        row.forceLayout();
        let on = null;
        for (let i = 0; i < row.children.length && !on; ++i)
            if (row.children[i].key === chosen)
                on = row.children[i];
        if (!on || width <= 0)
            return;
        const from = on.x - beside, to = on.x + on.width + beside + keptWidth;
        const wanted = from < view.contentX ? from : to > view.contentX + width ? Math.min(from, to - width) : view.contentX;
        view.contentX = Math.max(0, Math.min(row.width - width, wanted));
    }
    onChosenChanged: {
        moved = false;
        Qt.callLater(reveal);
    }
    onWidthChanged: Qt.callLater(reveal)
    onKeptWidthChanged: {
        if (!moved)
            Qt.callLater(reveal);
    }

    height: 44
    clip: true
    Flickable {
        id: view
        anchors.fill: parent
        contentWidth: row.width
        contentHeight: height
        flickableDirection: Flickable.HorizontalFlick
        boundsBehavior: Flickable.StopAtBounds
        onMovementStarted: line.moved = true
        Row {
            id: row
            // With other buttons, or other numbers in them.
            onWidthChanged: {
                if (!line.moved)
                    Qt.callLater(line.reveal);
            }
        }
    }
    // A mouse has one wheel, and this only goes sideways.
    WheelHandler {
        acceptedDevices: PointerDevice.Mouse | PointerDevice.TouchPad
        enabled: !line.still
        onWheel: event => {
            line.moved = true;
            view.contentX = Math.max(0, Math.min(view.contentWidth - view.width, view.contentX - (event.pixelDelta.y || event.angleDelta.y / 2)));
        }
    }
}
