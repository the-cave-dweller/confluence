// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
import QtQuick
import QtQuick.Templates as Base
import Confluence

// Everything that was sent in the conversation on screen, in the place of its
// messages: pictures and videos, files, what can be heard, and links.
Item {
    id: shared
    property int most: 860
    property string tab: "looks"
    readonly property MediaList current: Shared[tab]

    Component.onCompleted: {
        Shared.open();
        Qt.callLater(looks.fill);
    }
    Component.onDestruction: Shared.close()
    function reopen() {
        Shared.open();
        Qt.callLater(tab === "looks" ? looks.fill : lines.fill);
    }
    onTabChanged: Qt.callLater(tab === "looks" ? looks.fill : lines.fill)
    Rectangle { anchors.fill: parent; color: Theme.window }
    MouseArea { anchors.fill: parent }
    Connections {
        target: shared.current
        function onPaged() { Qt.callLater(shared.tab === "looks" ? looks.fill : lines.fill); }
    }
    Connections {
        target: Chat
        // Loaded again after the daemon was away, or under another id.
        function onReloaded() { shared.reopen(); }
        function onFollowed() { shared.reopen(); }
    }

    Choices {
        id: tabs
        x: Math.round((parent.width - width) / 2)
        y: 8
        width: Math.min(parent.width - 16, 520)
        name: "media-tab"
        ways: [{ id: "looks", title: T.of("Photos and videos") }, { id: "files", title: T.of("Files") }, { id: "sounds", title: T.of("Voice and audio") }, { id: "links", title: T.of("Links") }]
        current: shared.tab
        onChosen: id => shared.tab = id
    }

    GridView {
        id: looks
        objectName: "media-grid"
        readonly property int columns: Math.max(3, Math.floor(width / 150))
        function fill() {
            if (visible && contentHeight - (contentY - originY) - height < 400)
                Shared.looks.more();
        }
        visible: shared.tab === "looks"
        anchors { top: tabs.bottom; topMargin: 8; left: parent.left; right: parent.right; bottom: parent.bottom; leftMargin: 3; rightMargin: 3 }
        clip: true
        boundsBehavior: Flickable.StopAtBounds
        cellWidth: Math.floor(width / columns)
        cellHeight: cellWidth
        model: Shared.looks
        Base.ScrollBar.vertical: Bar {}
        onContentYChanged: fill()
        onHeightChanged: Qt.callLater(fill)
        delegate: Base.AbstractButton {
            id: tile
            required property string message
            required property string kind
            required property string path
            required property string thumbnail
            required property string fileState
            required property int percent
            required property string file
            required property real length
            required property bool drawable
            readonly property bool here: fileState === "here"
            objectName: "media-look"
            width: looks.cellWidth
            height: looks.cellHeight
            Accessible.name: file
            onClicked: Ui.host.view(message, Shared.looks)
            background: Rectangle {
                anchors { fill: parent; margins: 2 }
                radius: 6
                color: tile.kind === "video" ? "#26262b" : Theme.press
                border.width: tile.visualFocus ? 2 : 0
                border.color: Theme.accentText
            }
            contentItem: Item {
                Image {
                    anchors { fill: parent; margins: 2 }
                    source: App.cover(tile.here && tile.kind === "image" && tile.drawable ? tile.path : tile.thumbnail, Math.round(6 * Screen.devicePixelRatio))
                    sourceSize: Qt.size(Math.ceil(width * Screen.devicePixelRatio), Math.ceil(height * Screen.devicePixelRatio))
                    fillMode: Image.Stretch
                    retainWhileLoading: true
                }
                MediaMark {
                    visible: tile.kind === "video" || !tile.here
                    anchors.centerIn: parent
                    size: 36
                    view: tile.fileState
                    percent: tile.percent
                }
                Rectangle {
                    visible: tile.kind === "video" && tile.length > 0
                    anchors { left: parent.left; bottom: parent.bottom; margins: 6 }
                    width: lasts.width + 10
                    height: lasts.height + 4
                    radius: height / 2
                    color: "#99000000"
                    Txt { id: lasts; anchors.centerIn: parent; text: App.clock(tile.length); color: "#ffffff"; font.pixelSize: Math.min(Theme.small, 13); wrapMode: Text.NoWrap }
                }
            }
        }
    }

    ListView {
        id: lines
        objectName: "media-list"
        function fill() {
            if (visible && contentHeight - (contentY - originY) - height < 400)
                shared.current.more();
        }
        visible: shared.tab !== "looks"
        anchors { top: tabs.bottom; topMargin: 8; left: parent.left; right: parent.right; bottom: parent.bottom }
        clip: true
        spacing: 2
        boundsBehavior: Flickable.StopAtBounds
        model: shared.tab === "looks" ? null : shared.current
        Base.ScrollBar.vertical: Bar {}
        onContentYChanged: fill()
        onHeightChanged: Qt.callLater(fill)
        delegate: SharedRow {
            width: lines.width
            most: shared.most
            list: shared.current
        }
    }

    Spinner {
        visible: shared.current.loading
        anchors.horizontalCenter: parent.horizontalCenter
        y: shared.current.empty || looks.count + lines.count === 0 ? 120 : parent.height - height - 12
    }
    EmptyPage {
        objectName: "media-nothing"
        anchors { top: tabs.bottom; topMargin: 8; left: parent.left; right: parent.right; bottom: parent.bottom }
        visible: shared.current.empty
        icon: ({ looks: "pictures", files: "file", sounds: "music", links: "link" })[shared.tab]
        title: T.of("No results")
    }
}
