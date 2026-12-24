// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
import QtQuick
import QtQuick.Templates as Base
import Confluence

// The sticker panel under the composer: the network they come from on the first
// line, the category or the search on the second, and the stickers.
Item {
    id: panel
    property bool shown: false
    readonly property int cell: Math.floor(grid.width / Math.max(4, Math.floor(grid.width / 68)))

    visible: height > 0
    height: shown ? 44 + 44 + 176 : 0
    clip: true
    Behavior on height { NumberAnimation { duration: Motion.normal; easing.type: Easing.OutCubic } }
    onShownChanged: {
        if (shown)
            Library.ensureLoaded();
        else
            looking.checked = false;
    }

    StickerView { id: stickers; query: looking.checked ? field.text : "" }

    SourceRow {
        id: sources
        anchors { left: parent.left; right: looking.left }
        view: stickers
    }
    IconButton {
        id: looking
        objectName: "sticker-search"
        anchors.right: add.left
        checkable: true
        name: "search"
        text: T.of("Search stickers")
        onCheckedChanged: {
            if (checked)
                field.forceActiveFocus();
            else
                field.clear();
        }
    }
    IconButton {
        id: add
        objectName: "sticker-add"
        anchors.right: parent.right
        name: "plus"
        text: T.of("Add stickers")
        onClicked: Ui.menu(add, [
            { text: T.of("Import pictures or packs…"), icon: "import",
                run: () => Ui.files("several", { filters: Pack.filters }, files => Library.importFrom(files)) },
            { text: T.of("Import a folder…"), icon: "folder", run: () => Ui.files("folder", {}, files => Library.importFrom(files)) },
        ])
    }

    ListView {
        id: tabs
        y: 44
        width: parent.width
        height: 44
        visible: !looking.checked
        orientation: ListView.Horizontal
        boundsBehavior: Flickable.StopAtBounds
        clip: true
        spacing: 2
        model: stickers.tabs
        delegate: Base.AbstractButton {
            id: tab
            required property var modelData
            readonly property bool current: stickers.tab === modelData.id
            objectName: "sticker-tab"
            height: 44
            width: Math.max(44, name.visible ? name.width + 24 : 0)
            Accessible.name: modelData.title
            background: Item {
                Rectangle {
                    anchors { fill: parent; margins: 3 }
                    radius: 10
                    color: tab.current ? Qt.alpha(Theme.accent, 0.26) : tab.pressed ? Theme.press : tab.hovered ? Theme.hover : "transparent"
                }
            }
            contentItem: Item {
                Icon { anchors.centerIn: parent; visible: !name.visible; name: tab.modelData.icon ?? ""; size: 20; color: tab.current ? Theme.accentText : Theme.text }
                Txt {
                    id: name
                    anchors.centerIn: parent
                    visible: text !== ""
                    width: Math.min(implicitWidth, 160)
                    text: tab.modelData.label ?? ""
                    wrapMode: Text.NoWrap
                    elide: Text.ElideRight
                }
            }
            onClicked: stickers.tab = modelData.id
        }
    }
    SearchField {
        id: field
        objectName: "sticker-field"
        y: 44
        width: parent.width
        visible: looking.checked
        hint: T.of("Emoji, pack or word")
        Keys.onEscapePressed: looking.checked = false
    }

    GridView {
        id: grid
        anchors { top: parent.top; topMargin: 92 }
        width: parent.width
        height: 172
        clip: true
        boundsBehavior: Flickable.StopAtBounds
        cellWidth: panel.cell
        cellHeight: panel.cell
        model: panel.shown ? stickers : null
        Base.ScrollBar.vertical: Bar {}
        delegate: MouseArea {
            id: cell
            required property string sticker
            required property string path
            required property var icons
            objectName: "sticker-cell"
            width: grid.cellWidth
            height: grid.cellHeight
            acceptedButtons: Qt.LeftButton | Qt.RightButton
            Accessible.role: Accessible.Button
            Accessible.name: T.of("Send sticker")
            Rectangle { anchors { fill: parent; margins: 1 } radius: 8; color: cell.pressed ? Theme.press : "transparent" }
            Image {
                anchors { fill: parent; margins: 4 }
                source: App.picture(cell.path, 0)
                sourceSize: Qt.size(64 * Screen.devicePixelRatio, 64 * Screen.devicePixelRatio)
                fillMode: Image.PreserveAspectFit
            }
            // Where it comes from only needs telling among several networks.
            Rectangle {
                visible: stickers.source === "all" && stickers.sources.length > 0 && cell.icons.length > 0
                anchors { right: parent.right; bottom: parent.bottom; margins: 2 }
                width: 18
                height: 18
                radius: 9
                color: Qt.alpha(Theme.window, 0.85)
                Icon { anchors.centerIn: parent; size: 12; name: cell.icons[0] ?? "" }
            }
            onClicked: event => event.button === Qt.RightButton ? preview.show(sticker) : Chat.sendSticker(sticker)
            onPressAndHold: event => { if (event.button === Qt.LeftButton) preview.show(sticker); }
        }
    }
    Txt {
        anchors.centerIn: grid
        width: Math.min(parent.width - 48, 420)
        visible: panel.shown && grid.count === 0
        text: stickers.emptyText
        color: Theme.dim
        horizontalAlignment: Text.AlignHCenter
    }

    StickerPreview { id: preview; view: stickers }
}
