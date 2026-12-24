// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
import QtQuick
import QtQuick.Templates as Base
import Confluence

// The conversation: its header, the messages and the composer.
Item {
    id: page
    property bool canGoBack: false
    readonly property int most: 760
    // Where short notes about the conversation go: over its messages.
    readonly property alias ground: view
    signal back()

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
            visible: page.canGoBack
            x: 4
            anchors.verticalCenter: parent.verticalCenter
            name: "back"
            text: T.of("Back")
            onClicked: page.back()
        }
        Avatar {
            id: face
            x: page.canGoBack ? 50 : 14
            anchors.verticalCenter: parent.verticalCenter
            size: 36
            name: Chat.name
            path: Chat.avatar
        }
        Column {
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
            anchors { right: parent.right; rightMargin: 6; verticalCenter: parent.verticalCenter }
            IconButton { visible: Chat.calls; objectName: "call-video"; name: "camera"; text: T.of("Video call"); onClicked: Chat.call(true) }
            IconButton { visible: Chat.calls; objectName: "call-voice"; name: "phone"; text: T.of("Voice call"); onClicked: Chat.call(false) }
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
        anchors { top: header.bottom; left: parent.left; right: parent.right; bottom: composer.top }
        model: Chat
        // The first of the model is the newest, at the bottom.
        verticalLayoutDirection: ListView.BottomToTop
        spacing: 6
        // Upside down: the header is the space under the newest.
        header: Item { width: 1; height: 8 }
        footer: Item { width: 1; height: 8 }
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
                // Again, when it is the one of before.
                view.sought = "";
                view.sought = message;
                Qt.callLater(view.goTo, row);
            }
            // A page that did not fill the view asks for the next one.
            function onPaged(asked) { Qt.callLater(view.wantOlder, asked); }
        }
    }

    Composer {
        id: composer
        visible: Chat.open
        anchors { left: parent.left; right: parent.right; bottom: parent.bottom }
        height: visible ? implicitHeight : 0
        most: page.most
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
