// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
import QtQuick
import QtQuick.Templates as Base
import Confluence

// The conversation: its header, the messages and the composer.
Item {
    id: page
    property bool canGoBack: false
    readonly property int most: 760
    // What is in the place of the messages: `search`, `media` or nothing.
    property string over
    // Where short notes about the conversation go: over its messages.
    readonly property Item ground: covering.item ?? view
    signal back()

    function search() {
        if (!Chat.searchable || !Chat.open)
            return;
        if (over === "search") {
            field.forceActiveFocus();
            return;
        }
        cover("search");
        field.forceActiveFocus();
    }
    function cover(what) {
        composer.rest();
        over = what;
    }
    function uncover() {
        if (over === "search")
            Found.query = "";
        over = "";
    }
    Connections {
        target: Chat
        function onOpened() { page.uncover(); }
        function onClosed() { page.uncover(); }
        // A message is to be shown.
        function onHuntingChanged() { if (Chat.hunting) page.uncover(); }
    }

    Rectangle {
        anchors.fill: parent
        visible: Chat.open
        color: Theme.background
    }
    Image {
        anchors { top: header.bottom; left: parent.left; right: parent.right; bottom: parent.bottom }
        visible: Chat.open
        source: App.picture(Theme.wallpaper, 0)
        // As large as a screen at most, whatever the photo is.
        sourceSize: Theme.wallpaper ? Qt.size(2560, 2560) : Qt.size(0, 0)
        fillMode: Image.PreserveAspectCrop
        clip: true
    }

    Rectangle {
        id: header
        width: parent.width
        height: 56
        visible: Chat.open
        color: Theme.window
        z: 1
        IconButton {
            id: leave
            objectName: "chat-back"
            visible: page.canGoBack || page.over !== ""
            x: 4
            anchors.verticalCenter: parent.verticalCenter
            name: "back"
            text: T.of("Back")
            onClicked: page.over ? page.uncover() : page.back()
        }
        SearchField {
            id: field
            objectName: "chat-search"
            visible: page.over === "search"
            anchors { left: leave.right; leftMargin: 4; right: parent.right; rightMargin: 8; verticalCenter: parent.verticalCenter }
            hint: T.of("Search in this chat")
            onTextChanged: Found.query = text
            Connections { target: page; function onOverChanged() { if (page.over !== "search") field.clear(); } }
        }
        Column {
            visible: page.over === "media"
            anchors { left: leave.right; leftMargin: 6; right: parent.right; rightMargin: 12; verticalCenter: parent.verticalCenter }
            Txt { width: parent.width; text: T.of("Media"); font.weight: Font.DemiBold; wrapMode: Text.NoWrap; elide: Text.ElideRight }
            Txt { width: parent.width; text: Chat.name; color: Theme.dim; font.pixelSize: Theme.small; wrapMode: Text.NoWrap; elide: Text.ElideRight }
        }
        Avatar {
            id: face
            visible: page.over === ""
            x: page.canGoBack ? 50 : 14
            anchors.verticalCenter: parent.verticalCenter
            size: 36
            name: Chat.name
            path: Chat.avatar
        }
        Column {
            visible: page.over === ""
            anchors { left: face.right; leftMargin: 12; right: buttons.left; rightMargin: 8; verticalCenter: parent.verticalCenter }
            Txt {
                width: parent.width
                text: Chat.name
                font.weight: Font.DemiBold
                wrapMode: Text.NoWrap
                elide: Text.ElideRight
            }
            Txt {
                visible: text !== ""
                width: parent.width
                text: Chat.detail
                color: Theme.dim
                font.pixelSize: Theme.small
                wrapMode: Text.NoWrap
                elide: Text.ElideRight
            }
        }
        Row {
            id: buttons
            visible: page.over === ""
            anchors { right: parent.right; rightMargin: 6; verticalCenter: parent.verticalCenter }
            IconButton { visible: Chat.calls; objectName: "call-video"; name: "camera"; text: T.of("Video call"); onClicked: Chat.call(true) }
            IconButton { visible: Chat.calls; objectName: "call-voice"; name: "phone"; text: T.of("Voice call"); onClicked: Chat.call(false) }
            IconButton {
                id: more
                objectName: "chat-menu"
                visible: Chat.searchable || Chat.keepable
                name: "more"
                text: T.of("Menu")
                onClicked: {
                    const entries = [];
                    if (Chat.searchable) {
                        entries.push({ text: T.of("Media"), icon: "pictures", run: () => page.cover("media") });
                        entries.push({ text: T.of("Search in this chat"), icon: "search", run: () => page.search() });
                    }
                    if (Chat.keepable)
                        entries.push({ text: T.of("Keep the media of this conversation"), icon: "star", checked: Chat.keepMedia, run: () => Chat.setKeepMedia(!Chat.keepMedia) });
                    Ui.menu(more, entries);
                }
            }
        }
        Rectangle { anchors.bottom: parent.bottom; width: parent.width; height: 1; color: Theme.line }
    }

    ListView {
        id: view
        objectName: "messages"
        // At the end: what arrives keeps the end in sight.
        property bool stuck: true
        readonly property real fromEnd: -(contentY + height) + (originY + contentHeight)
        // The message that was asked for.
        property string sought
        function toEnd() {
            stuck = true;
            positionViewAtBeginning();
        }
        function stay() {
            if (stuck)
                positionViewAtBeginning();
        }
        // The message in the middle stays where it is when one under it gets
        // another height: a part that joins its album late, or what an edit
        // makes longer. Its lower edge, now and when it was last looked at.
        property Item kept: null
        property real keptAt: 0
        property bool settling: false
        readonly property real keptEdge: kept ? kept.y + kept.height : 0
        function keep() {
            kept = itemAt(width / 2, contentY + height / 2);
            keptAt = keptEdge;
        }
        function settle() {
            const by = kept && !stuck && !moving ? keptEdge - keptAt : 0;
            if (by !== 0)
                contentY = Math.max(originY, Math.min(contentY + by, originY + contentHeight - height));
            settling = false;
            keep();
        }
        onKeptEdgeChanged: {
            settling = true;
            Qt.callLater(view.settle);
        }
        // Brings a message to the middle. Those on the way are only guessed at
        // until they were on screen, so it looks again.
        function goTo(row) {
            positionViewAtIndex(row, ListView.Center);
            Qt.callLater(() => positionViewAtIndex(row, ListView.Center));
        }
        // `asked`: by the user, scrolling. That counts while others load, too.
        function wantOlder(asked) {
            if (Chat.open && Chat.more && (asked || !Chat.loading) && contentY - originY < 400)
                Chat.loadOlder(asked);
        }

        visible: Chat.open
        enabled: page.over === ""
        anchors { top: header.bottom; left: parent.left; right: parent.right; bottom: composer.top }
        // Out of the way of the menu of a message.
        transform: Translate {
            y: -Ui.lift
            Behavior on y { NumberAnimation { duration: Motion.normal; easing.type: Easing.OutCubic } }
        }
        model: Chat
        // The first of the model is the newest, at the bottom.
        verticalLayoutDirection: ListView.BottomToTop
        // Upside down: the header is the space under the newest. Each message
        // has some above it.
        header: Item { width: 1; height: 8 }
        footer: Item { width: 1; height: 2 }
        clip: true
        boundsBehavior: Flickable.StopAtBounds
        cacheBuffer: 600
        Base.ScrollBar.vertical: Bar { id: bar }
        delegate: MessageRow {
            width: view.width
            most: page.most
            sought: view.sought === message
        }
        onMovementEnded: stuck = fromEnd < 80
        onContentYChanged: {
            if (moving)
                stuck = fromEnd < 80;
            if (!settling)
                keep();
            wantOlder(moving || bar.pressed);
        }
        onCountChanged: Qt.callLater(view.stay)
        onContentHeightChanged: if (!moving) Qt.callLater(view.stay)
        onHeightChanged: Qt.callLater(view.stay)
        Connections {
            target: Chat
            function onSent() { view.toEnd(); }
            function onOpened() { view.toEnd(); }
            function onReloaded() { view.toEnd(); }
            function onReached(row, message) {
                view.stuck = false;
                view.sought = message;
                light.restart();
                Qt.callLater(view.goTo, row);
            }
            // A page that did not fill the view asks for the next one.
            function onPaged(asked) { Qt.callLater(view.wantOlder, asked); }
        }
    }

    // The one that was asked for stands out for a second.
    Timer { id: light; interval: 1000; onTriggered: view.sought = "" }

    // It is being looked for in older pages.
    Rectangle {
        visible: Chat.hunting && Chat.loading
        objectName: "hunting"
        anchors { horizontalCenter: view.horizontalCenter; top: view.top; topMargin: 12 }
        width: 44
        height: 44
        radius: 22
        color: Theme.card
        border.width: 1
        border.color: Theme.line
        Spinner { anchors.centerIn: parent }
    }

    Composer {
        id: composer
        visible: Chat.open
        enabled: page.over === ""
        anchors { left: parent.left; right: parent.right; bottom: parent.bottom }
        height: visible ? implicitHeight : 0
        most: page.most
    }

    Loader {
        id: covering
        anchors { top: header.bottom; left: parent.left; right: parent.right; bottom: parent.bottom }
        active: page.over !== ""
        sourceComponent: page.over === "search" ? found : media
    }
    Component {
        id: found
        ChatSearch {
            most: page.most
            onWanted: message => Chat.reach(message)
        }
    }
    Component { id: media; SharedMedia { most: page.most } }

    // Files over the conversation, from another program.
    DropSpot {
        id: spot
        objectName: "drop-spot"
        anchors { top: header.bottom; left: parent.left; right: parent.right; bottom: parent.bottom }
        visible: Chat.open && page.over === ""
        Rectangle {
            objectName: "drop-frame"
            visible: spot.over
            anchors.fill: parent
            color: Qt.alpha(Theme.window, 0.85)
            DashesItem { anchors { fill: parent; margins: 12 } radius: 16; color: Theme.accentText }
            Txt {
                anchors.centerIn: parent
                width: Math.min(implicitWidth, parent.width - 64)
                text: T.fill("Drop to send to {}", Chat.name)
                font.pixelSize: Theme.fontSize + 3
                font.weight: Font.DemiBold
                horizontalAlignment: Text.AlignHCenter
            }
        }
    }

    // Beside the list, while no chat is chosen.
    Column {
        visible: !Chat.open
        anchors.centerIn: parent
        spacing: 14
        Icon { anchors.horizontalCenter: parent.horizontalCenter; name: "chat"; size: 80; color: Theme.dim }
        Txt { text: T.of("Select a chat"); font.pixelSize: Theme.fontSize + 5; font.weight: Font.Bold; color: Theme.dim }
    }
}
