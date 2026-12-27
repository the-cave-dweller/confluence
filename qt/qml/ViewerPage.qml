// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
import QtQuick
import Confluence

// One picture or video of the viewer. A file that is not here is asked for
// when its page is shown, except one the server has no more, which waits for a
// tap.
Item {
    id: page
    required property string message
    required property string kind
    required property string path
    required property string thumbnail
    required property string fileState
    required property int percent
    required property string note
    required property int pictureWidth
    required property int pictureHeight
    required property bool animated
    // Of the copy that is here, or of the best one there is.
    required property string quality
    // {who, when, text}
    required property var about
    // Whether it is the one on show.
    property bool current: false
    // A video that was opened by a tap plays by itself.
    property bool plays: false
    property bool quiet: false
    // It will play as soon as it is read.
    property bool starting: false

    readonly property bool video: kind === "video"
    // One that is on its way out is here, too.
    required property bool goesUp
    readonly property bool here: fileState === "here" || goesUp
    // The file on show. It stays until the page is left, also when it is
    // deleted meanwhile. A better copy of a picture takes its place; a video
    // goes on with the one that plays.
    property string held
    readonly property FilmItem film: movie.item
    readonly property bool broken: film !== null && film.trouble !== FilmItem.Trouble.None
    readonly property bool zoomed: zoom > 1

    // How far a finger has it below its place, and whether one does. Let go so far
    // down, it is given up.
    property real fallen: 0
    readonly property bool falls: pull.active && !zoomed
    readonly property int gone: 80

    signal tapped()
    signal dropped()

    function settle() {
        if (here && !(video && current && held !== "" && !broken))
            held = path;
        else if (!here && !current)
            held = "";
    }
    onHereChanged: settle()
    onPathChanged: settle()
    onCurrentChanged: {
        settle();
        if (current) {
            show();
        } else {
            hold();
            zoom = 1;
            plays = false;
        }
    }
    Component.onCompleted: {
        settle();
        if (current)
            show();
    }
    function show() {
        if (here)
            Chat.use(message);
        else if (fileState === "remote" || fileState === "failed")
            Chat.fetch(message);
    }
    function start() {
        // One sound at a time.
        Player.pause();
        starting = true;
        film?.play();
    }

    // How much larger than the whole picture in the window, and how far its
    // middle is from the middle of the page.
    property real zoom: 1
    property point pan: Qt.point(0, 0)
    readonly property size whole: {
        const w = pictureWidth || 240, h = pictureHeight || 180;
        // A small one is not blown up, except the preview of what is to come.
        const scale = Math.min(width / w, height / h, held === "" ? Infinity : 2);
        return Qt.size(w * scale, h * scale);
    }
    // The zoom at which each point of the picture is one of the screen, or
    // twice the size when that is no larger.
    readonly property real natural: {
        const scale = pictureWidth / (whole.width * Screen.devicePixelRatio);
        return scale > 1.2 ? Math.min(8, scale) : 2;
    }
    function bound(x, y) {
        const w = Math.max(0, (whole.width * zoom - width) / 2), h = Math.max(0, (whole.height * zoom - height) / 2);
        pan = Qt.point(Math.max(-w, Math.min(w, x)), Math.max(-h, Math.min(h, y)));
    }
    // Keeps what is at a point of the page where it is.
    function zoomTo(value, at) {
        if (video || held === "")
            return;
        hold();
        const next = Math.max(1, Math.min(8, value)), grown = next / zoom;
        const x = (at?.x ?? width / 2) - width / 2, y = (at?.y ?? height / 2) - height / 2;
        zoom = next;
        bound(x - (x - pan.x) * grown, y - (y - pan.y) * grown);
    }
    // After a double tap what is seen follows on its way there, zoom and place
    // together: what is under the finger stays there.
    property real way: 1
    property real zoomBefore: 1
    property point panBefore: Qt.point(0, 0)
    readonly property real seenZoom: zoom + (zoomBefore - zoom) * (1 - way)
    readonly property point seenPan: Qt.point(pan.x + (panBefore.x - pan.x) * (1 - way), pan.y + (panBefore.y - pan.y) * (1 - way))
    // It goes on from what is seen.
    function hold() {
        glide.stop();
        const on = seenZoom, at = seenPan;
        way = 1;
        zoom = on;
        pan = at;
    }
    function glideTo(value, at) {
        const on = seenZoom, from = seenPan;
        zoomTo(value, at);
        zoomBefore = on;
        panBefore = from;
        glide.restart();
    }
    NumberAnimation { id: glide; target: page; property: "way"; from: 0; to: 1; duration: Motion.slow; easing.type: Easing.OutCubic }
    onWidthChanged: bound(pan.x, pan.y)
    onHeightChanged: bound(pan.x, pan.y)

    clip: true

    Item {
        id: sheet
        objectName: page.current ? "viewer-picture" : ""
        width: page.whole.width * page.seenZoom
        height: page.whole.height * page.seenZoom
        x: (page.width - width) / 2 + page.seenPan.x
        y: (page.height - height) / 2 + page.seenPan.y + page.fallen
        visible: !page.film?.drawn
        Loader {
            id: moving
            anchors.fill: parent
            active: page.held !== "" && page.animated && !page.video
            sourceComponent: Picture { path: page.held; animated: true; opened: page.current; whole: true }
        }
        Blend {
            // Every point of it, once the user wants to see them.
            property bool fine: false
            visible: !moving.active
            anchors.fill: parent
            stands: page.held === ""
            source: moving.active ? "" : App.picture(page.held !== "" && !page.video ? page.held : page.thumbnail, 0)
            sourceSize: fine || page.zoomed ? Qt.size(4096, 4096)
                : Qt.size(Math.ceil(page.width * Screen.devicePixelRatio), Math.ceil(page.height * Screen.devicePixelRatio))
            onStatusChanged: {
                if (status === Image.Ready && page.zoomed)
                    fine = true;
                else if (status === Image.Error && page.current && page.held !== "")
                    App.toast(T.of("Could not open the file"), false);
            }
            fillMode: Image.PreserveAspectFit
            mipmap: true
        }
    }
    Loader {
        id: movie
        width: page.width
        height: page.height
        y: page.fallen
        active: page.video && page.current && page.held !== ""
        sourceComponent: FilmItem {
            objectName: "film"
            path: page.held
            muted: page.quiet
            onPlayingChanged: page.starting = false
            Component.onCompleted: {
                page.starting = page.plays;
                // The page does not know it yet.
                if (page.plays)
                    Qt.callLater(page.start);
            }
        }
    }

    TapHandler {
        // A second tap acts at once; the first one waits to see whether one
        // comes.
        onTapped: point => {
            if (tapCount === 2) {
                alone.stop();
                page.glideTo(page.zoomed ? 1 : page.natural, point.position);
            } else {
                alone.restart();
            }
        }
    }
    Timer { id: alone; interval: Application.styleHints.mouseDoubleClickInterval; onTriggered: page.tapped() }
    PinchHandler {
        id: pinch
        property real from: 1
        target: null
        enabled: !page.video && page.held !== ""
        onActiveChanged: {
            if (active) {
                page.hold();
                from = page.zoom;
            }
        }
        onActiveScaleChanged: if (active) page.zoomTo(from * activeScale, centroid.position)
    }
    DragHandler {
        property point from
        target: null
        enabled: page.zoomed
        onActiveChanged: {
            if (active) {
                page.hold();
                from = page.pan;
            }
        }
        onTranslationChanged: if (active) page.bound(from.x + activeTranslation.x, from.y + activeTranslation.y)
    }
    // One that is not enlarged is dragged down to leave it. It follows the finger
    // exactly, and goes back when it is let go too early.
    DragHandler {
        id: pull
        target: null
        enabled: !page.zoomed && page.current
        xAxis.enabled: false
        onActiveChanged: {
            back.stop();
            if (active)
                page.fallen = 0;
            else if (page.fallen >= page.gone)
                page.dropped();
            else
                back.start();
        }
        onTranslationChanged: if (active) page.fallen = Math.max(0, activeTranslation.y)
    }
    NumberAnimation { id: back; target: page; property: "fallen"; to: 0; duration: Motion.normal; easing.type: Easing.OutCubic }
    WheelHandler {
        acceptedModifiers: Qt.ControlModifier
        target: null
        onWheel: event => page.zoomTo(page.zoom * Math.pow(1.25, event.angleDelta.y / 120), Qt.point(event.x, event.y))
    }

    // What is missing, or a video that waits to be played.
    Column {
        visible: !page.broken && (page.held === "" || (page.film !== null && !page.film.playing && !page.starting))
        opacity: page.fallen > 0 ? 0 : 1
        anchors.centerIn: parent
        spacing: 10
        MediaMark {
            id: mark
            objectName: page.current ? "viewer-mark" : ""
            anchors.horizontalCenter: parent.horizontalCenter
            size: 56
            // Seen on the black, too.
            fill: "#cc2e2e33"
            view: page.held !== "" ? "here" : page.fileState
            percent: page.percent
            Accessible.role: Accessible.Button
            Accessible.name: action || T.of("Play")
            Accessible.onPressAction: page.press()
            TapHandler { onTapped: page.press() }
        }
        Rectangle {
            anchors.horizontalCenter: parent.horizontalCenter
            visible: words.text !== ""
            width: words.width + 18
            height: words.height + 8
            radius: height / 2
            color: "#99000000"
            Txt {
                id: words
                anchors.centerIn: parent
                text: page.held !== "" ? "" : page.note
                color: "#ffffff"
                font.pixelSize: Theme.small
                wrapMode: Text.NoWrap
            }
        }
    }
    function press() {
        if (held !== "") {
            start();
        } else {
            plays = true;
            Gallery.touch(message);
        }
    }

    Rectangle {
        visible: page.broken
        anchors.centerIn: parent
        width: Math.min(420, page.width - 32)
        height: complaint.height + 40
        radius: 16
        color: "#d9202024"
        Column {
            id: complaint
            anchors.centerIn: parent
            width: parent.width - 36
            spacing: 16
            Icon { anchors.horizontalCenter: parent.horizontalCenter; name: "warning"; size: 32; color: "#ffffff" }
            Txt {
                objectName: "viewer-trouble"
                width: parent.width
                horizontalAlignment: Text.AlignHCenter
                color: "#ffffff"
                text: page.film?.trouble === FilmItem.Trouble.Decoder ? T.of("This video needs a decoder that is not installed (gstreamer1.0-libav).") : T.of("Could not play the video")
            }
            TextButton {
                objectName: "viewer-other"
                anchors.horizontalCenter: parent.horizontalCenter
                width: Math.min(implicitWidth, parent.width)
                suggested: true
                text: T.of("Open with another application")
                onClicked: App.openFile(page.held)
            }
        }
    }
}
