// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
import QtQuick
import QtQuick.Templates as Base
import Confluence

// The whole library, by packs or folders and by network, to put packs and
// stickers on a network or take them out, delete them and keep every network
// alike.
AppDialog {
    id: manager
    readonly property var view: shelf.view
    title: T.of("Sticker manager")
    wide: 560
    tall: 640
    foot: bar.height
    // The arrow and the keys leave the selection first.
    canGoBack: narrow && view.selecting
    onGoBack: view.selecting = false
    closePolicy: view.selecting ? Base.Popup.NoAutoClose : Base.Popup.CloseOnEscape
    onOpened: Library.readSync()
    onAboutToHide: view.selecting = false

    Shortcut {
        sequences: ["Back", "Esc"]
        enabled: manager.opened && manager.view.selecting
        // Later: from then on the same key closes the dialog.
        onActivated: Qt.callLater(() => { manager.view.selecting = false; })
    }

    function apply(method, network) {
        const chosen = view.picked;
        view.selecting = false;
        Library.applyToAll(chosen, method, network ?? "");
    }
    function places(button, add) {
        Ui.menu(button, view.targets(add).map(place => ({
            text: place.title, icon: place.icon, run: () => {
                if (!add)
                    manager.apply("unfile_sticker", place.id);
                // The selection stays, to try again once the network is connected.
                else if (Library.addTo(view.picked, place.id))
                    view.selecting = false;
            },
        })));
    }
    // The selection, or everything shown when nothing is selected.
    function exportThem() {
        const chosen = view.picked.length > 0 ? view.picked : view.shown();
        const name = view.source === "all" ? "stickers.zip" : "stickers-" + view.source + ".zip";
        Ui.files("save", { name: name }, files => Library.exportTo(chosen, files[0]));
    }

    actions: Row {
        IconButton {
            id: add
            objectName: "manager-add"
            name: "plus"
            text: T.of("Add stickers")
            onClicked: Ui.menu(add, Pack.ways)
        }
        IconButton {
            id: more
            readonly property var entries: (manager.view.empty ? [] : [
                { text: T.of("Export to a file…"), icon: "export", run: () => manager.exportThem() },
                { text: T.of("Select all shown"), icon: "select-all", run: () => manager.view.pickShown() },
            ]).concat(Library.syncCopies > 0 ? [{ text: T.of("Remove the copies"), icon: "undo", run: () => Pack.takeBack() }] : [])
            objectName: "manager-more"
            visible: entries.length > 0
            name: "more"
            text: T.of("Menu")
            onClicked: Ui.menu(more, entries)
        }
    }

    Group {
        id: alike
        anchors { top: parent.top; left: parent.left; right: parent.right; margins: 12; topMargin: 4 }
        SyncRow {}
    }
    Item {
        id: networks
        anchors { top: alike.bottom; topMargin: 6; left: parent.left; right: parent.right; leftMargin: 12; rightMargin: 12 }
        visible: !manager.view.empty || manager.view.sources.length > 0
        height: visible ? 44 : 0
        SourceRow {
            anchors { left: parent.left; right: select.left; rightMargin: 6 }
            view: manager.view
        }
        TextButton {
            id: select
            objectName: "manager-select"
            anchors.right: parent.right
            visible: !manager.view.empty
            text: T.of("Select")
            suggested: manager.view.selecting
            Accessible.role: Accessible.CheckBox
            Accessible.checked: suggested
            onClicked: manager.view.selecting = !manager.view.selecting
        }
    }
    Choices {
        id: grouping
        name: "manager-grouping"
        anchors { top: networks.bottom; topMargin: visible ? 6 : 0; left: parent.left; right: parent.right; leftMargin: 12; rightMargin: 12 }
        visible: manager.view.groupable
        height: visible ? 44 : 0
        ways: [{ id: "pack", title: T.of("By pack") }, { id: "folder", title: T.of("By folder") }, { id: "all", title: T.of("All together") }]
        current: manager.view.grouping
        onChosen: way => manager.view.grouping = way
    }

    StickerShelf {
        id: shelf
        anchors { top: grouping.bottom; topMargin: 4; left: parent.left; right: parent.right; bottom: bar.top; leftMargin: 12; rightMargin: 12 }
        managing: true
        side: 96
        looked: manager.visible
        onTapped: sticker => view.selecting ? view.pick(sticker) : preview.show(sticker)
        onHeld: sticker => view.pick(sticker)
    }

    // What can be done with the selection.
    Rectangle {
        id: bar
        readonly property int many: manager.view.picked.length
        anchors { left: parent.left; right: parent.right; bottom: parent.bottom; margins: manager.narrow ? 0 : 1 }
        height: many > 0 ? (manager.narrow ? 92 : 64) : 0
        visible: height > 0
        clip: true
        color: Theme.card
        bottomLeftRadius: manager.narrow ? 0 : 13
        bottomRightRadius: bottomLeftRadius
        Rectangle { width: parent.width; height: 1; color: Theme.line }
        Txt {
            objectName: "picked-count"
            x: manager.narrow ? 0 : 16
            y: manager.narrow ? 6 : 0
            width: manager.narrow ? parent.width : tools.x - x
            height: manager.narrow ? 24 : parent.height
            horizontalAlignment: manager.narrow ? Text.AlignHCenter : Text.AlignLeft
            verticalAlignment: Text.AlignVCenter
            wrapMode: Text.NoWrap
            text: T.fill("{} selected", bar.many)
        }
        Row {
            id: tools
            readonly property real each: manager.narrow ? Math.min(150, (parent.width - 16) / 3) : 104
            anchors.bottom: parent.bottom
            anchors.bottomMargin: 4
            x: manager.narrow ? (parent.width - width) / 2 : parent.width - width - 8
            CaptionButton { id: addTo; objectName: "add-to"; width: tools.each; name: "plus"; text: T.of("Add to…"); onClicked: manager.places(addTo, true) }
            CaptionButton { id: takeOut; objectName: "take-out"; width: tools.each; name: "minus"; text: T.of("Take out of…"); onClicked: manager.places(takeOut, false) }
            CaptionButton {
                objectName: "delete-picked"
                width: tools.each
                name: "trash"
                ink: Theme.error
                text: T.of("Delete from the library")
                caption: T.of("Delete")
                onClicked: Ui.ask(T.of("Delete the stickers?"),
                    T.count("{} sticker will be deleted from the library and from the networks where it can be removed.",
                        "{} stickers will be deleted from the library and from the networks where they can be removed.", bar.many),
                    T.of("Delete"), true, () => manager.apply("remove_sticker"))
            }
        }
    }

    StickerPreview { id: preview; view: manager.view }
}
