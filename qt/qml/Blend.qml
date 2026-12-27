// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
import QtQuick
import Confluence

// A picture that may take the place of its preview: it comes in over that.
Item {
    id: blend
    property string source
    property size sourceSize
    property int fillMode: Image.Stretch
    property bool mipmap: false
    // What stands in for the picture is shown. The same one at another size, or a
    // better copy of it, takes its place unseen.
    property bool stands: false
    readonly property alias status: now.status
    // How much of the picture is there.
    readonly property alias seen: now.opacity

    // The last one that was drawn, and whether another is to come in over it.
    property string drawn
    property bool comes: false
    property bool made: false
    Component.onCompleted: made = true
    onStandsChanged: {
        comes = made && !stands && Motion.on;
        if (comes)
            Qt.callLater(blend.wait);
    }
    // The one before is still there while the other is read. There may be none:
    // what was sent from here is the picture that stood in for it.
    function wait() {
        if (!comes)
            return;
        if (String(now.source) === drawn)
            comes = false;
        else
            before.source = drawn;
    }
    function look() {
        if (now.status === Image.Error)
            before.source = "";
        if (now.status !== Image.Ready || String(now.source) === drawn)
            return;
        if (comes && Motion.on) {
            before.source = drawn;
            fade.run();
        } else {
            before.source = "";
        }
        comes = false;
        drawn = now.source;
    }

    Image {
        id: before
        anchors.fill: parent
        sourceSize: blend.sourceSize
        fillMode: blend.fillMode
        mipmap: blend.mipmap
    }
    Image {
        id: now
        anchors.fill: parent
        source: blend.source
        sourceSize: blend.sourceSize
        fillMode: blend.fillMode
        mipmap: blend.mipmap
        // The one before stays until this one is read.
        retainWhileLoading: true
        onStatusChanged: blend.look()
        // One that was read before is there at once.
        onSourceChanged: Qt.callLater(blend.look)
    }
    Fade { id: fade; target: now; onFinished: before.source = "" }
}
