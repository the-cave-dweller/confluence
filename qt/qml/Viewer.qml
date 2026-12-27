// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
import QtQuick
import QtQuick.Templates as Base
import Confluence

// The pictures and videos of the conversation, one at a time over the whole
// window: a page of it and not a window of its own, which not every shell of a
// phone would make as large.
FocusScope {
    id: viewer
    objectName: "viewer"
    // The one on show.
    property string message
    // How large the window was before it filled the screen.
    property int size: -1
    property bool bars: true
    readonly property bool narrow: width < 700
    readonly property Item page: view.currentItem
    readonly property FilmItem film: page?.film ?? null
    readonly property bool plays: film !== null && !page.broken
    readonly property var about: page?.about ?? ({})
    // Short notes stay off what is written at the foot.
    readonly property int foot: bars ? bottom.height : 0

    signal closed()

    // `list`: the page of shared media it was opened from, if it was.
    function open(id, list) {
        ready = false;
        const at = Gallery.open(id, list ?? null);
        if (at < 0) {
            closed();
            return;
        }
        message = id;
        first = id;
        view.currentIndex = at;
        view.positionViewAtIndex(at, ListView.SnapPosition);
        ready = true;
        forceActiveFocus();
        Ui.cover(viewer);
        wake();
        if (Motion.on)
            arrival.restart();
    }
    function close() {
        ready = false;
        Ui.uncover(viewer);
        Gallery.close();
        if (size >= 0)
            Ui.host.visibility = size;
        closed();
    }
    // A video without sound is followed by one without sound.
    property bool quiet: false
    // The one that was opened by a tap, until another is seen, and whether the
    // list is at it.
    property string first
    property bool ready: false

    // The list is at a page. It may have the number of the one before it, when
    // that one is gone.
    function follow() {
        if (!ready)
            return;
        if (view.count === 0) {
            close();
            return;
        }
        const id = Gallery.messageAt(view.currentIndex);
        if (id === "")
            return;
        message = id;
        Gallery.shown = id;
        if (message !== first)
            first = "";
    }
    // `by`: 1 for the next one in time.
    function turn(by) {
        const to = Gallery.rowOf(message) - by;
        if (to >= 0 && to < view.count)
            view.currentIndex = to;
    }
    function toggleScreen() {
        if (size >= 0) {
            Ui.host.visibility = size;
            size = -1;
        } else {
            size = Ui.host.visibility;
            Ui.host.visibility = Window.FullScreen;
        }
    }
    // It comes up over the conversation.
    ParallelAnimation {
        id: arrival
        NumberAnimation { target: viewer; property: "opacity"; from: 0; to: 1; duration: Motion.slow; easing.type: Easing.OutCubic }
        NumberAnimation { target: view; property: "scale"; from: 0.92; to: 1; duration: Motion.slow; easing.type: Easing.OutCubic }
    }
    // The bars are there while something is done, and go after a while.
    function wake() {
        bars = true;
        rest.restart();
    }
    Timer {
        id: rest
        interval: 3000
        onTriggered: {
            // They stay while the user is at one, and over a page with
            // nothing to look at.
            if (above.hovered || below.hovered || seek.pressed || (viewer.page?.broken ?? false))
                restart();
            else
                viewer.bars = false;
        }
    }

    // What can be done with the file on show.
    function acts() {
        return Acts.entriesOf(Gallery, message, ["save", "open-with", "drop"]);
    }

    // It got another name when it was sent.
    Connections {
        target: Gallery
        function onShownChanged() {
            if (viewer.ready && Gallery.shown !== "" && Gallery.rowOf(viewer.message) < 0)
                viewer.message = Gallery.shown;
        }
    }
    Connections {
        target: Chat
        // The user took the file on show off this device.
        function onFileDropped(message) {
            if (message === viewer.message)
                viewer.close();
        }
        // Another conversation, or none.
        function onOpened() { viewer.close(); }
        function onClosed() { viewer.close(); }
    }
    Connections {
        target: Calls
        function onBegins() { viewer.film?.pause(); }
    }
    Connections {
        target: App
        function onVisibleChanged() {
            if (!App.visible)
                viewer.film?.pause();
        }
    }

    Keys.onPressed: event => {
        // Through the video, and from its ends to the next page. Twice in a
        // row goes back from the beginning of one that plays, too.
        const jumps = plays && (event.key === Qt.Key_Left ? film.position > 1000 : film.position < film.length - 100);
        switch (event.key) {
        case Qt.Key_Escape:
        case Qt.Key_Back:
            close();
            break;
        case Qt.Key_Left:
            jumps ? film.seek(film.position - 5000) : turn(-1);
            break;
        case Qt.Key_Right:
            jumps ? film.seek(film.position + 5000) : turn(1);
            break;
        case Qt.Key_Plus:
        case Qt.Key_Equal:
            page?.zoomTo(page.zoom * 1.25);
            break;
        case Qt.Key_Minus:
            page?.zoomTo(page.zoom / 1.25);
            break;
        case Qt.Key_0:
            page?.zoomTo(1);
            break;
        case Qt.Key_Space:
            if (plays)
                film.playing ? film.pause() : page.start();
            break;
        case Qt.Key_F11:
            toggleScreen();
            break;
        default:
            break;
        }
        wake();
        // Nothing of the conversation below gets a key.
        event.accepted = event.key !== Qt.Key_Tab && event.key !== Qt.Key_Backtab;
    }

    // The conversation shows through as a picture is dragged down.
    Rectangle {
        objectName: "viewer-black"
        anchors.fill: parent
        color: "#000000"
        opacity: 1 - Math.min(1, (viewer.page?.fallen ?? 0) / Math.max(1, viewer.height / 2))
    }
    HoverHandler {
        property point last
        onPointChanged: {
            // It reports the same place again whenever something moves there.
            if (point.position === last || !hovered)
                return;
            last = point.position;
            if (!(viewer.page?.falls ?? false))
                viewer.wake();
        }
    }

    ListView {
        id: view
        objectName: "viewer-pages"
        anchors.fill: parent
        model: Gallery
        orientation: ListView.Horizontal
        // The first of the model is the newest: time goes to the right.
        layoutDirection: Qt.RightToLeft
        snapMode: ListView.SnapOneItem
        highlightRangeMode: ListView.StrictlyEnforceRange
        preferredHighlightBegin: 0
        preferredHighlightEnd: width
        highlightMoveDuration: Motion.normal
        highlightMoveVelocity: -1
        boundsBehavior: Flickable.StopAtBounds
        interactive: count > 1 && !(viewer.page?.zoomed ?? false) && !(viewer.page?.falls ?? false)
        // The ones beside it are read before they are wanted.
        cacheBuffer: Math.max(0, width)
        onCurrentIndexChanged: viewer.follow()
        onCurrentItemChanged: viewer.follow()
        onCountChanged: viewer.follow()
        onWidthChanged: positionViewAtIndex(currentIndex, ListView.SnapPosition)
        delegate: ViewerPage {
            width: view.width
            height: view.height
            current: viewer.ready && ListView.isCurrentItem
            plays: viewer.first === message
            quiet: viewer.quiet
            onTapped: viewer.bars ? viewer.bars = false : viewer.wake()
            onFallsChanged: falls ? viewer.bars = false : viewer.wake()
            onDropped: viewer.close()
        }
    }

    // The keyboard stays with the page after a tap on any of these.
    component Tool: IconButton { color: "#ffffff"; focusPolicy: Qt.TabFocus }
    component Round: Tool {
        width: 48
        height: 48
        filled: true
        fill: "#99000000"
        ink: "#ffffff"
    }
    Round {
        objectName: "viewer-older"
        visible: !viewer.narrow && viewer.bars && view.currentIndex < view.count - 1
        anchors { left: parent.left; leftMargin: 14; verticalCenter: parent.verticalCenter }
        name: "back"
        text: T.of("Previous")
        onClicked: viewer.turn(-1)
    }
    Round {
        objectName: "viewer-newer"
        visible: !viewer.narrow && viewer.bars && view.currentIndex > 0
        anchors { right: parent.right; rightMargin: 14; verticalCenter: parent.verticalCenter }
        name: "next"
        text: T.of("Next")
        onClicked: viewer.turn(1)
    }

    Rectangle {
        id: top
        width: parent.width
        height: 56
        color: "#b3000000"
        opacity: viewer.bars ? 1 : 0
        visible: opacity > 0
        Behavior on opacity { NumberAnimation { duration: Motion.quick } }
        HoverHandler { id: above }
        Tool {
            id: leave
            objectName: "viewer-close"
            x: 6
            anchors.verticalCenter: parent.verticalCenter
            name: viewer.narrow ? "back" : "close"
            text: viewer.narrow ? T.of("Back") : T.of("Close")
            onClicked: viewer.close()
        }
        Column {
            anchors { left: leave.right; leftMargin: 8; right: tools.left; rightMargin: 12; verticalCenter: parent.verticalCenter }
            Txt { objectName: "viewer-who"; width: parent.width; text: viewer.about.who ?? ""; color: "#ffffff"; font.weight: Font.DemiBold; wrapMode: Text.NoWrap; elide: Text.ElideRight }
            Row {
                width: parent.width
                spacing: 6
                Txt {
                    id: when
                    objectName: "viewer-when"
                    width: Math.min(Math.ceil(implicitWidth), parent.width - (better.visible ? better.width + parent.spacing : 0))
                    text: viewer.about.when ?? ""
                    color: "#c8c8cc"
                    font.pixelSize: Theme.small
                    wrapMode: Text.NoWrap
                    elide: Text.ElideRight
                }
                QualityMark { id: better; anchors.verticalCenter: when.verticalCenter; quality: viewer.page?.quality ?? "" }
            }
        }
        Row {
            id: tools
            anchors { right: parent.right; rightMargin: 6; verticalCenter: parent.verticalCenter }
            Tool {
                objectName: "viewer-full"
                // A phone shows it on all of its screen already.
                visible: !viewer.narrow
                name: "full-screen"
                text: T.of("Full screen")
                onClicked: viewer.toggleScreen()
            }
            Tool {
                id: more
                objectName: "viewer-menu"
                // Looked at again with everything that changes on the page.
                visible: [viewer.about, viewer.page?.fileState, viewer.message] && viewer.acts().length > 0
                name: "more"
                text: T.of("Menu")
                onClicked: Ui.menu(more, viewer.acts())
            }
        }
    }

    Rectangle {
        id: bottom
        anchors.bottom: parent.bottom
        width: parent.width
        readonly property bool wanted: viewer.plays || said.text !== ""
        height: wanted ? lines.height + 16 : 0
        color: "#b3000000"
        opacity: viewer.bars && wanted ? 1 : 0
        visible: opacity > 0
        Behavior on opacity { NumberAnimation { duration: Motion.quick } }
        HoverHandler { id: below }
        Column {
            id: lines
            anchors.horizontalCenter: parent.horizontalCenter
            y: 8
            width: Math.min(parent.width - 16, 900)
            spacing: 4
            Row {
                id: controls
                visible: viewer.plays
                width: parent.width
                height: 44
                Tool {
                    id: go
                    objectName: "viewer-play"
                    name: viewer.film?.playing ? "pause" : "play"
                    text: viewer.film?.playing ? T.of("Pause") : T.of("Play")
                    onClicked: viewer.film.playing ? viewer.film.pause() : viewer.page.start()
                }
                Base.Slider {
                    id: seek
                    objectName: "viewer-seek"
                    focusPolicy: Qt.TabFocus
                    width: parent.width - go.width - time.width - quiet.width - 8
                    height: 44
                    from: 0
                    to: Math.max(1, viewer.film?.length ?? 1)
                    // The hand on it says more than the video.
                    value: viewer.film?.position ?? 0
                    onMoved: viewer.film?.seek(value)
                    background: Rectangle {
                        x: 8
                        y: Math.round((seek.height - height) / 2)
                        width: seek.width - 16
                        height: 4
                        radius: 2
                        color: "#59ffffff"
                        Rectangle { width: seek.visualPosition * parent.width; height: 4; radius: 2; color: "#ffffff" }
                    }
                    handle: Rectangle {
                        x: 8 + seek.visualPosition * (seek.width - 16) - 8
                        y: Math.round((seek.height - 16) / 2)
                        width: 16
                        height: 16
                        radius: 8
                        color: "#ffffff"
                    }
                }
                Txt {
                    id: time
                    objectName: "viewer-time"
                    height: 44
                    leftPadding: 6
                    rightPadding: 6
                    verticalAlignment: Text.AlignVCenter
                    text: App.clock(viewer.film?.position ?? 0) + " / " + App.clock(viewer.film?.length ?? 0)
                    color: "#ffffff"
                    font.pixelSize: Theme.small
                    wrapMode: Text.NoWrap
                }
                Tool {
                    id: quiet
                    objectName: "viewer-sound"
                    name: viewer.quiet ? "sound-off" : "sound"
                    text: viewer.quiet ? T.of("Turn the sound on") : T.of("Turn the sound off")
                    onClicked: viewer.quiet = !viewer.quiet
                }
            }
            Flickable {
                id: words
                visible: said.text !== ""
                width: parent.width
                height: Math.min(said.height, Math.round(viewer.height * 0.3))
                contentHeight: said.height
                clip: true
                boundsBehavior: Flickable.StopAtBounds
                Txt {
                    id: said
                    objectName: "viewer-words"
                    x: 8
                    width: parent.width - 16
                    topPadding: 4
                    bottomPadding: 4
                    text: viewer.about.text ?? ""
                    color: "#ffffff"
                    horizontalAlignment: Text.AlignHCenter
                }
            }
        }
    }
}
