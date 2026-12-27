// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
import QtQuick
import QtQuick.Templates as Base
import Confluence

// The panel under the composer, with emoji and stickers: a search and how they
// are grouped on the first line, what there is of them on the second, and the
// stickers under it by sections.
Item {
    id: panel
    property bool shown: false
    readonly property bool narrow: Ui.host?.narrow ?? false
    // Whether something in it is left before it is.
    readonly property bool searched: field.length > 0
    signal emoji(string sign)

    // As the keyboard it takes the place of, but the conversation stays in
    // sight.
    readonly property int tall: Math.min(narrow ? 320 : 260, Math.max(200, (Ui.host?.height ?? 720) - 200))
    readonly property var ways: [{ id: "pack", title: T.of("By pack"), icon: "list" }, { id: "folder", title: T.of("By folder"), icon: "folder" },
        { id: "all", title: T.of("All together"), icon: "grid" }]

    function forget() { field.clear(); }

    visible: height > 0
    // By whole points, or the messages above it would drift.
    property int open: shown ? tall : 0
    height: open
    clip: true
    Behavior on open { NumberAnimation { duration: Motion.normal; easing.type: Easing.OutCubic } }
    onShownChanged: if (!shown) forget()

    SearchField {
        id: field
        objectName: "sticker-field"
        anchors { left: parent.left; right: grouping.left; rightMargin: 4 }
        hint: T.of("Emoji, pack or word")
    }
    Loader {
        id: grouping
        readonly property var view: shelf.view
        active: view.groupable
        anchors.right: add.left
        width: !active ? 0 : panel.narrow ? 44 : 3 * 48
        height: 44
        sourceComponent: panel.narrow ? one : three
        Component {
            id: one
            IconButton {
                id: way
                objectName: "sticker-grouping"
                readonly property var current: panel.ways.find(way => way.id === shelf.view.grouping) ?? panel.ways[0]
                name: current.icon
                text: T.of("Group the stickers") + ": " + current.title
                onClicked: Ui.menu(way, panel.ways.map(way => ({ text: way.title, icon: way.icon, checked: way.id === shelf.view.grouping, run: () => shelf.view.grouping = way.id })))
            }
        }
        Component {
            id: three
            Choices {
                name: "sticker-grouping"
                ways: panel.ways
                current: shelf.view.grouping
                onChosen: way => shelf.view.grouping = way
            }
        }
    }
    IconButton {
        id: add
        objectName: "sticker-add"
        anchors.right: parent.right
        name: "plus"
        text: T.of("Add stickers")
        onClicked: Ui.menu(add, Pack.ways)
    }

    ListView {
        id: strip
        objectName: "sticker-strip"
        y: 44
        width: parent.width
        height: 44
        orientation: ListView.Horizontal
        boundsBehavior: Flickable.StopAtBounds
        clip: true
        model: shelf.view.strip
        function reveal() {
            for (let i = 0; i < count; ++i)
                if (itemAtIndex(i)?.tab === shelf.view.current)
                    positionViewAtIndex(i, ListView.Contain);
        }
        Connections {
            target: shelf.view
            function onCurrentChanged() { Qt.callLater(strip.reveal); }
        }
        // A mouse has one wheel, and this only goes sideways.
        WheelHandler {
            acceptedDevices: PointerDevice.Mouse | PointerDevice.TouchPad
            enabled: strip.contentWidth > strip.width
            onWheel: event => strip.contentX = Math.max(0, Math.min(strip.contentWidth - strip.width, strip.contentX - (event.pixelDelta.y || event.angleDelta.y / 2)))
        }
        delegate: Base.AbstractButton {
            id: button
            required property string tab
            required property string sign
            required property string picture
            required property string label
            required property string title
            readonly property bool current: shelf.view.current === tab
            readonly property bool chosen: shelf.view.chosen === tab
            objectName: "sticker-tab"
            width: 44
            height: 44
            text: title
            Accessible.name: title
            Accessible.role: Accessible.PageTab
            Accessible.selected: current || chosen
            background: Item {
                Rectangle {
                    anchors { fill: parent; margins: 2 }
                    radius: 10
                    color: button.chosen ? Qt.alpha(Theme.accent, 0.25) : button.pressed ? Theme.press : button.hovered || button.visualFocus ? Theme.hover : "transparent"
                }
                Rectangle {
                    visible: button.current
                    anchors { left: parent.left; right: parent.right; bottom: parent.bottom; leftMargin: 4; rightMargin: 4 }
                    height: 3
                    radius: 1.5
                    color: Theme.accent
                }
            }
            contentItem: Item {
                Icon { anchors.centerIn: parent; visible: button.sign !== "" && button.picture === ""; name: button.sign; size: 20; color: button.current ? Theme.accentText : Theme.text }
                Image {
                    anchors.centerIn: parent
                    width: 32
                    height: 32
                    source: button.picture ? App.picture(button.picture, 0) : ""
                    sourceSize: Qt.size(32 * Screen.devicePixelRatio, 32 * Screen.devicePixelRatio)
                    fillMode: Image.PreserveAspectFit
                }
                Text { anchors.centerIn: parent; text: button.label; color: Theme.text; font.pixelSize: 20 }
            }
            onClicked: {
                // What else is written is no longer looked for.
                if (tab !== "emoji")
                    panel.forget();
                shelf.view.turnTo(tab);
            }
            Loader {
                active: button.hovered
                sourceComponent: Tip { parent: button; text: button.title; visible: true }
            }
        }
    }

    Loader {
        anchors { left: parent.left; right: parent.right; top: parent.top; topMargin: 92 }
        height: panel.tall - 92
        active: panel.height > 0 && shelf.view.emoji
        sourceComponent: EmojiGrid {
            own: false
            query: field.text
            onPicked: sign => {
                // Where the user is, whatever stickers come.
                shelf.view.emoji = true;
                panel.emoji(sign);
            }
        }
    }
    StickerShelf {
        id: shelf
        visible: !view.emoji
        y: 90
        width: parent.width
        height: panel.tall - 90
        side: panel.narrow ? 84 : 72
        looked: panel.shown
        query: field.text
        onTapped: sticker => Chat.sendSticker(sticker)
        onHeld: sticker => preview.show(sticker)

        // The network these come from.
        Base.AbstractButton {
            id: source
            readonly property var face: shelf.view.sourceFace
            objectName: "sticker-source"
            visible: shelf.view.sources.length > 0
            width: row.width + 16
            height: parent.height
            text: face.title ?? ""
            Accessible.name: text
            Accessible.role: Accessible.ComboBox
            background: Item {
                Rectangle {
                    anchors { fill: parent; topMargin: 2; bottomMargin: 2 }
                    radius: 10
                    color: source.pressed ? Theme.press : source.hovered || source.visualFocus ? Theme.hover : "transparent"
                }
            }
            contentItem: Item {
                Row {
                    id: row
                    anchors.centerIn: parent
                    spacing: 6
                    Icon { anchors.verticalCenter: parent.verticalCenter; name: source.face.icon ?? ""; size: 18 }
                    Txt { visible: !panel.narrow; anchors.verticalCenter: parent.verticalCenter; text: source.text; font.weight: Font.DemiBold; wrapMode: Text.NoWrap }
                    Icon { anchors.verticalCenter: parent.verticalCenter; name: "down"; size: 14 }
                }
            }
            onClicked: Ui.menu(source, shelf.view.sources.map(one => ({ text: one.title, icon: one.icon, checked: one.id === shelf.view.source, run: () => shelf.view.source = one.id })))
            Loader {
                active: source.hovered && panel.narrow
                sourceComponent: Tip { parent: source; text: source.text; visible: true }
            }
        }
    }

    StickerPreview { id: preview; view: shelf.view; sends: true }
}
