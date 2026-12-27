// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
import QtQuick
import QtQuick.Templates as Base
import Confluence

// A sticker seen large, moving if it does, with what can be done with it.
Base.Popup {
    id: preview
    required property var view
    // Whether it can be sent from here.
    property bool sends: false
    property string sticker
    property var about: ({})

    function show(id) {
        sticker = id;
        about = view.describe(id);
        open();
        (sends ? send : favorite).forceActiveFocus();
    }
    function save(network) {
        Library.saveIn(sticker, network);
    }

    // What changes of it while it is open shows. One that goes away is still
    // seen until it is closed.
    Connections {
        target: Library
        enabled: preview.visible
        function onChanged() {
            const now = preview.view.describe(preview.sticker);
            if (now.path !== undefined)
                preview.about = now;
        }
    }

    parent: Base.Overlay.overlay
    modal: true
    focus: true
    padding: 16
    width: 300
    height: Math.min(column.height + 32, (parent?.height ?? 0) - 24)
    x: Math.round(((parent?.width ?? 0) - width) / 2)
    y: Math.round(((parent?.height ?? 0) - height) / 2)
    onAboutToShow: Ui.cover(contentItem)
    onAboutToHide: Ui.uncover(contentItem)
    // It grows out of the small one, which is below.
    transformOrigin: Base.Popup.Bottom
    enter: Transition {
        NumberAnimation { property: "opacity"; from: 0.4; to: 1; duration: Motion.normal }
        NumberAnimation { property: "scale"; from: 0.35; to: 1; duration: Motion.normal; easing.type: Easing.OutBack; easing.overshoot: 0.8 }
    }
    exit: Transition { NumberAnimation { property: "opacity"; from: 1; to: 0; duration: Motion.quick } }
    Base.Overlay.modal: Rectangle { color: "#80000000" }
    background: Rectangle { color: Theme.window; radius: 16; border.width: 1; border.color: Theme.line }
    contentItem: Flickable {
        id: page
        objectName: "sticker-preview"
        // Short notes go under it, where there is room, and not over what it
        // offers.
        readonly property int foot: preview.y > 72 ? -72 : 0
        contentHeight: column.height
        clip: true
        boundsBehavior: Flickable.StopAtBounds
        Column {
            id: column
            width: page.width
            spacing: 14
            Loader {
                anchors.horizontalCenter: parent.horizontalCenter
                width: 220
                height: 220
                active: preview.visible && preview.about.path !== undefined
                sourceComponent: Picture {
                    id: large
                    path: preview.about.path
                    animated: preview.about.animated
                    opened: true
                    TapHandler { onTapped: large.play() }
                }
            }
            // What it stands for and the pack it is of.
            Txt {
                width: parent.width
                visible: text !== ""
                text: preview.about.about ?? ""
                color: Theme.dim
                font.pixelSize: Theme.small
                horizontalAlignment: Text.AlignHCenter
                wrapMode: Text.NoWrap
                elide: Text.ElideRight
            }
            TextButton {
                id: send
                objectName: "preview-send"
                visible: preview.sends
                width: parent.width
                suggested: true
                text: T.of("Send")
                onClicked: {
                    preview.close();
                    Chat.sendSticker(preview.sticker);
                }
            }
            TextButton {
                objectName: "preview-share-whatsapp"
                visible: preview.about.share === true && Settings.values.accounts?.whatsapp === "arton"
                width: parent.width
                text: T.of("Share on WhatsApp · ARTON")
                onClicked: Ui.shareWhatsapp(preview.about.path)
            }
            Row {
                anchors.horizontalCenter: parent.horizontalCenter
                CaptionButton {
                    id: favorite
                    objectName: "preview-favorite"
                    width: 86
                    round: true
                    ink: preview.about.favorite ? Theme.accentText : Theme.text
                    name: preview.about.favorite ? "star" : "star-off"
                    text: preview.about.favorite ? T.of("Remove from favourites") : T.of("Add to favourites")
                    caption: T.of("Favourite")
                    onClicked: Library.setFavorite(preview.sticker, !preview.about.favorite)
                }
                CaptionButton {
                    id: save
                    objectName: "preview-save"
                    visible: (preview.about.networks ?? []).length > 0
                    width: 96
                    round: true
                    name: "download"
                    text: T.of("Save in…")
                    onClicked: Ui.menu(save, preview.about.networks.map(network => ({ text: network.title, icon: network.icon, run: () => preview.save(network.id) })))
                }
                CaptionButton {
                    objectName: "preview-delete"
                    width: 86
                    round: true
                    ink: Theme.error
                    name: "trash"
                    text: T.of("Delete sticker")
                    caption: T.of("Delete")
                    onClicked: Ui.ask(T.of("Delete the sticker?"),
                        T.count("{} sticker will be deleted from the library and from the networks where it can be removed.",
                            "{} stickers will be deleted from the library and from the networks where they can be removed.", 1),
                        T.of("Delete"), true, () => {
                            const id = preview.sticker;
                            preview.close();
                            Library.remove(id);
                        })
                }
            }
        }
    }
}
