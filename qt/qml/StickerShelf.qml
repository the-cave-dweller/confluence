// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
import QtQuick
import QtQuick.Templates as Base
import Confluence

// Stickers by sections, one under the other, with the heading of the one in
// sight on top. Only what is near is made.
Item {
    id: shelf
    readonly property alias view: view
    property alias side: view.side
    property alias managing: view.managing
    property alias looked: view.looked
    property alias query: view.query
    // At the end of the heading on top.
    default property alias ends: head.ends
    signal tapped(string sticker)
    signal held(string sticker)

    readonly property bool narrow: Ui.host?.narrow ?? false

    function menuOf(item, section, part, position) {
        const about = view.about(section, part);
        const entries = (about.acts ?? []).map(act => shelf.entry(act, section, about));
        if (entries.length > 0)
            Ui.menu(item, entries, position ?? undefined);
    }
    function entry(act, section, about) {
        switch (act) {
        case "move":
            return { text: T.of("Move to folder…"), icon: "folder", entries: about.folders.map(folder => ({
                text: folder.title, icon: "folder", checked: folder.id === about.folder, run: () => Library.movePack(about.pack, folder.id) })).concat(
                [{ text: T.of("New folder…"), icon: "folder-new", run: () => Ui.prompt(T.of("New folder"), "", T.of("Name of the folder"), false, T.of("Create"),
                    name => Library.makeFolder(name.trim(), about.pack)) }],
                about.folders.some(folder => folder.id === about.folder)
                    ? [{ text: T.of("No folder"), icon: "close", run: () => Library.movePack(about.pack, "") }] : []) };
        case "link":
            return { text: T.of("Copy link"), icon: "copy", run: () => {
                App.copy(about.link);
                App.toast(T.of("Link copied"));
            } };
        case "all":
            return { text: T.of("Select all of this pack"), icon: "select-all", run: () => view.pickAll(about.stickers) };
        case "rename-pack":
            return { text: T.of("Rename pack…"), icon: "edit", run: () => Ui.prompt(T.of("Rename in Confluence"), "", T.of("Pack name"), false, T.of("Rename"),
                name => Library.renamePack(about.pack, name), about.title) };
        case "restore-pack":
            return { text: T.of("Restore original name"), icon: "undo", run: () => Library.restorePackName(about.pack) };
        case "rename":
            return { text: T.of("Rename…"), icon: "edit", run: () => Ui.prompt(T.of("Rename the folder"), "", T.of("Name of the folder"), false, T.of("Rename"),
                name => Library.renameFolder(about.folder, name.trim()), about.title) };
        case "delete":
            return { text: T.of("Delete folder"), icon: "trash", danger: true, run: () => Ui.ask(T.of("Delete this folder?"), T.of("The packs go back to their own folder"),
                T.of("Delete"), true, () => Library.deleteFolder(about.folder)) };
        }
    }

    StickerView {
        id: view
        width: flick.width
        height: flick.height
        top: flick.contentY
        headHeight: shelf.narrow ? 44 : 36
        onWentTo: top => {
            flick.cancelFlick();
            flick.contentY = top;
        }
        onApproves: (pack, section, network) => Ui.menu(head, [
            { text: T.of("Add in WhatsApp…"), icon: "plus", run: () => Ui.host.official("stickers", JSON.stringify({ source: pack })) },
            { text: T.of("Do not add it"), icon: "minus", run: () => Library.setOnNetwork(section, network, false) },
        ])
        onAsks: (question, section, network) => Ui.ask(question, "", T.of("Remove"), true, () => Library.setOnNetwork(section, network, false))
    }

    SectionHead {
        id: head
        objectName: "section-head"
        visible: !view.empty
        width: parent.width
        height: view.headHeight
        section: view.head
        offers: view.managing
        onMarked: network => view.tapMark(view.head.key, network)
        onOpened: (item, position) => shelf.menuOf(item, view.head.key, -1, position)
    }
    Rectangle {
        anchors.bottom: flick.top
        width: parent.width
        height: 1
        color: Theme.line
        visible: head.visible && flick.contentY > 0
    }
    Flickable {
        id: flick
        objectName: "sticker-shelf"
        anchors { top: head.bottom; left: parent.left; right: parent.right; bottom: parent.bottom }
        contentHeight: view.contentHeight
        clip: true
        boundsBehavior: Flickable.StopAtBounds
        Base.ScrollBar.vertical: Bar {}

        Repeater {
            model: view.tiles
            StickerTile {
                objectName: "sticker-cell"
                side: view.side
                selecting: view.selecting
                onClicked: shelf.tapped(sticker)
                onHeld: shelf.held(sticker)
            }
        }
        Repeater {
            model: view.lines
            Loader {
                id: line
                required property string kind
                required property real atY
                required property real high
                required property string section
                required property int part
                required property string title
                required property var face
                y: atY
                width: flick.width
                height: high
                sourceComponent: kind === "head" ? heading : kind === "failure" ? failure : caption
                Component {
                    id: heading
                    SectionHead {
                        objectName: "section-line"
                        section: line.face
                        offers: view.managing
                        onMarked: network => view.tapMark(line.section, network)
                        onOpened: (item, position) => shelf.menuOf(item, line.section, -1, position)
                    }
                }
                // Over what a folder has of one pack.
                Component {
                    id: caption
                    Txt {
                        leftPadding: 10
                        rightPadding: 10
                        text: line.title
                        color: Theme.dim
                        opacity: line.face.archived ? 0.55 : 1
                        font.pixelSize: Theme.small
                        verticalAlignment: Text.AlignVCenter
                        wrapMode: Text.NoWrap
                        elide: Text.ElideRight
                        TapHandler { acceptedButtons: Qt.LeftButton; onLongPressed: shelf.menuOf(parent, line.section, line.part, point.position) }
                        OtherTap { onTapped: event => shelf.menuOf(parent, line.section, line.part, event.position) }
                    }
                }
                Component {
                    id: failure
                    Item {
                        Base.AbstractButton {
                            id: again
                            objectName: "pack-failure"
                            anchors { fill: parent; margins: 2 }
                            text: T.of("Could not download. Tap to try again")
                            Accessible.name: text
                            Accessible.description: line.title
                            background: Rectangle {
                                radius: 10
                                color: again.pressed ? Qt.tint(Theme.press, Theme.press) : Theme.press
                                border.width: again.visualFocus ? 2 : 0
                                border.color: Theme.accentText
                            }
                            contentItem: Txt {
                                leftPadding: 8
                                rightPadding: 8
                                text: again.text
                                font.weight: Font.DemiBold
                                // Smaller before it is cut.
                                fontSizeMode: Text.HorizontalFit
                                minimumPixelSize: Theme.small
                                horizontalAlignment: Text.AlignHCenter
                                verticalAlignment: Text.AlignVCenter
                                wrapMode: Text.NoWrap
                                elide: Text.ElideRight
                            }
                            onClicked: view.tryAgain(line.section)
                            Loader {
                                active: again.hovered && line.title !== ""
                                sourceComponent: Tip { parent: again; text: line.title; visible: true }
                            }
                        }
                    }
                }
            }
        }
    }
    EmptyPage {
        objectName: "shelf-nothing"
        anchors.fill: parent
        visible: view.managing && view.empty && view.looked
        icon: "confluence-sticker-symbolic"
        title: T.of("No stickers here")
        help: T.of("Save the ones you receive, or import pictures and packs from the sticker panel.")
    }
    Txt {
        anchors.centerIn: parent
        width: Math.min(parent.width - 48, 420)
        visible: !view.managing && view.empty && view.looked
        text: view.emptyText
        color: Theme.dim
        horizontalAlignment: Text.AlignHCenter
    }
}
