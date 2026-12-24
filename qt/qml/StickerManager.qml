// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
import QtQuick
import QtQuick.Templates as Base
import Confluence

// The whole library, by network and pack, to add stickers to a network, take
// them out of one, delete them and keep every network alike.
AppDialog {
    id: manager
    title: T.of("Sticker manager")
    wide: 620
    tall: 680
    foot: bar.height
    onOpened: {
        Library.ensureLoaded();
        Library.readSync();
    }

    function apply(method, network) {
        const chosen = stickers.picked;
        stickers.unpick();
        Library.applyToAll(chosen, method, network ?? "");
    }
    function places(button, add) {
        Ui.menu(button, stickers.targets(add).map(place => ({
            text: place.title, icon: place.icon, run: () => {
                if (!add)
                    manager.apply("unfile_sticker", place.id);
                // The selection stays, to try again once the network is connected.
                else if (Library.addTo(stickers.picked, place.id))
                    stickers.unpick();
            },
        })));
    }

    actions: Row {
        IconButton {
            name: "import"
            text: T.of("Import pictures or packs…")
            onClicked: Ui.files("several", { filters: Pack.filters }, files => Library.importFrom(files))
        }
        IconButton {
            name: "export"
            text: T.of("Export to a file…")
            // The selection, or everything shown when nothing is selected.
            onClicked: {
                const chosen = stickers.picked.length > 0 ? stickers.picked : stickers.shown();
                if (chosen.length === 0) {
                    App.toast(T.of("No stickers here"));
                    return;
                }
                const name = stickers.source === "all" ? "stickers.zip" : "stickers-" + stickers.source + ".zip";
                Ui.files("save", { name: name }, files => Library.exportTo(chosen, files[0]));
            }
        }
    }

    StickerView { id: stickers; managing: true }

    Group {
        id: alike
        anchors { top: parent.top; left: parent.left; right: parent.right; margins: 12; topMargin: 4 }
        ActionRow {
            title: T.of("Keep all networks alike")
            subtitle: Library.syncText
            last: !undo.visible
            Toggle {
                objectName: "sync-toggle"
                on: Library.syncOn
                Accessible.name: T.of("Keep all networks alike")
                onClicked: {
                    if (Library.syncOn)
                        Library.setSync(false);
                    else
                        Ui.ask(T.of("Keep all networks alike?"), Library.syncPlan, T.of("Synchronise"), false, () => Library.setSync(true));
                }
            }
        }
        ActionRow {
            id: undo
            objectName: "sync-undo"
            visible: Library.syncCopies > 0
            tappable: true
            last: true
            name: "undo"
            title: T.of("Remove the copies")
            onClicked: Ui.ask(T.of("Remove the copies?"),
                T.count("The copy made by the sync will be removed from the networks. The stickers stay in the library.",
                    "The {} copies made by the sync will be removed from the networks. The stickers stay in the library.", Library.syncCopies),
                T.of("Remove the copies"), true, () => Library.undoSync())
        }
    }

    Item {
        id: filters
        anchors { top: alike.bottom; topMargin: 8; left: parent.left; right: parent.right; leftMargin: 12; rightMargin: 12 }
        // The networks get a line of their own when they do not fit.
        readonly property bool split: width < 44 * stickers.sources.length + packs.implicitWidth + 56
        height: split ? 90 : 44
        SourceRow {
            anchors { left: parent.left; right: filters.split ? parent.right : packs.left; rightMargin: filters.split ? 0 : 6 }
            view: stickers
        }
        TextButton {
            id: packs
            objectName: "pack-filter"
            readonly property bool one: stickers.tab.startsWith("pack:")
            anchors { right: all.left; bottom: parent.bottom }
            width: Math.min(implicitWidth, filters.width - 50)
            name: "down"
            text: one ? stickers.tab.slice(5) : T.of("All packs")
            onClicked: Ui.menu(packs, [{ text: T.of("All packs"), checked: !one, run: () => stickers.tab = "everything" }].concat(
                stickers.packs.map(pack => ({ text: pack, checked: stickers.tab === "pack:" + pack, run: () => stickers.tab = "pack:" + pack }))))
        }
        IconButton {
            id: all
            objectName: "pick-all"
            anchors { right: parent.right; bottom: parent.bottom }
            name: "select-all"
            text: T.of("Select all shown")
            onClicked: stickers.pickShown()
        }
    }

    GridView {
        id: grid
        anchors { top: filters.bottom; topMargin: 6; left: parent.left; right: parent.right; bottom: bar.top; leftMargin: 12; rightMargin: 12 }
        clip: true
        boundsBehavior: Flickable.StopAtBounds
        cellWidth: Math.floor(width / Math.max(3, Math.floor(width / 84)))
        cellHeight: 98
        model: stickers
        Base.ScrollBar.vertical: Bar {}
        delegate: Base.AbstractButton {
            id: cell
            required property string sticker
            required property string path
            required property bool favorite
            required property var icons
            required property bool isPicked
            objectName: "manager-cell"
            width: grid.cellWidth
            height: grid.cellHeight
            Accessible.role: Accessible.CheckBox
            Accessible.checked: isPicked
            Accessible.name: T.of("Sticker")
            onClicked: stickers.pick(sticker)
            background: Item {
                Rectangle {
                    anchors { fill: parent; margins: 2 }
                    radius: 10
                    color: cell.isPicked ? Qt.alpha(Theme.accent, 0.32) : cell.pressed ? Theme.press : cell.hovered ? Theme.hover : "transparent"
                    border.width: cell.isPicked ? 2 : 0
                    border.color: Theme.accent
                }
            }
            contentItem: Item {
                Image {
                    anchors.horizontalCenter: parent.horizontalCenter
                    y: 7
                    width: 66
                    height: 66
                    source: App.picture(cell.path, 0)
                    sourceSize: Qt.size(66 * Screen.devicePixelRatio, 66 * Screen.devicePixelRatio)
                    fillMode: Image.PreserveAspectFit
                }
                // The networks that hold it.
                Row {
                    anchors { horizontalCenter: parent.horizontalCenter; bottom: parent.bottom; bottomMargin: 7 }
                    spacing: 3
                    Repeater {
                        model: (cell.icons.length > 0 ? cell.icons : ["pictures"]).concat(cell.favorite ? ["star"] : [])
                        Icon { required property string modelData; name: modelData; size: 13; color: Theme.dim }
                    }
                }
                Rectangle {
                    visible: cell.isPicked
                    anchors { right: parent.right; top: parent.top; margins: 6 }
                    width: 20
                    height: 20
                    radius: 10
                    color: Theme.accent
                    Icon { anchors.centerIn: parent; name: "check"; size: 14; color: Theme.onAccent }
                }
            }
        }
    }
    Column {
        visible: stickers.count === 0
        anchors.centerIn: grid
        width: Math.min(parent.width - 48, 360)
        spacing: 10
        Icon { anchors.horizontalCenter: parent.horizontalCenter; name: "confluence-sticker-symbolic"; size: 56; color: Theme.dim }
        Txt { width: parent.width; horizontalAlignment: Text.AlignHCenter; font.weight: Font.Bold; text: T.of("No stickers here") }
        Txt {
            width: parent.width
            horizontalAlignment: Text.AlignHCenter
            color: Theme.dim
            text: T.of("Save the ones you receive, or import pictures and packs from the sticker panel.")
        }
    }

    // What can be done with the selection.
    Rectangle {
        id: bar
        anchors { left: parent.left; right: parent.right; bottom: parent.bottom; margins: 1 }
        height: stickers.picked.length > 0 ? tools.height + 16 : 0
        visible: height > 0
        clip: true
        color: Theme.card
        radius: manager.narrow ? 0 : 13
        Flow {
            id: tools
            anchors { left: parent.left; right: parent.right; margins: 8; verticalCenter: parent.verticalCenter }
            spacing: 4
            Txt {
                height: 44
                verticalAlignment: Text.AlignVCenter
                leftPadding: 4
                rightPadding: 2
                wrapMode: Text.NoWrap
                text: T.fill("{} selected", stickers.picked.length)
            }
            TextButton { id: addTo; objectName: "add-to"; width: implicitWidth - 12; text: T.of("Add to…"); onClicked: manager.places(addTo, true) }
            TextButton { id: takeOut; objectName: "take-out"; width: implicitWidth - 12; text: T.of("Take out of…"); onClicked: manager.places(takeOut, false) }
            IconButton {
                objectName: "delete-picked"
                name: "trash"
                color: Theme.error
                text: T.of("Delete from the library")
                onClicked: Ui.ask(T.of("Delete the stickers?"),
                    T.count("{} sticker will be deleted from the library and from the networks where it can be removed.",
                        "{} stickers will be deleted from the library and from the networks where they can be removed.", stickers.picked.length),
                    T.of("Delete"), true, () => manager.apply("remove_sticker"))
            }
        }
    }
}
