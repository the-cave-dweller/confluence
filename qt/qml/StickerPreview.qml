// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
import QtQuick
import QtQuick.Templates as Base
import Confluence

// A sticker seen large, moving if it does, with what can be done with it.
Base.Popup {
    id: preview
    required property var view
    property string sticker
    property var about: ({})

    function show(id) {
        sticker = id;
        about = view.describe(id);
        open();
    }
    function act(run) {
        const id = sticker;
        close();
        run(id);
    }

    parent: Base.Overlay.overlay
    modal: true
    focus: true
    padding: 10
    width: 272
    height: Math.min(column.height + 20, (parent?.height ?? 0) - 24)
    x: Math.round(((parent?.width ?? 0) - width) / 2)
    y: Math.round(((parent?.height ?? 0) - height) / 2)
    enter: Transition {
        NumberAnimation { property: "opacity"; from: 0; to: 1; duration: 110 }
        NumberAnimation { property: "scale"; from: 0.92; to: 1; duration: 110 }
    }
    Base.Overlay.modal: Rectangle { color: "#80000000" }
    background: Rectangle { color: Theme.window; radius: 16; border.width: 1; border.color: Theme.line }
    contentItem: Flickable {
        contentHeight: column.height
        clip: true
        boundsBehavior: Flickable.StopAtBounds
        Column {
            id: column
            width: parent.width
            Loader {
                anchors.horizontalCenter: parent.horizontalCenter
                width: 220
                height: 220
                active: preview.visible && preview.about.path !== undefined
                sourceComponent: preview.about.animated ? moving : still
            }
            Component {
                id: still
                Image {
                    source: App.picture(preview.about.path, 0)
                    sourceSize: Qt.size(220 * Screen.devicePixelRatio, 220 * Screen.devicePixelRatio)
                    fillMode: Image.PreserveAspectFit
                }
            }
            Component {
                id: moving
                AnimatedImage {
                    source: App.fileUrl(preview.about.path)
                    cache: false
                    playing: App.visible
                    fillMode: Image.PreserveAspectFit
                    mipmap: true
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
                topPadding: 4
                bottomPadding: 4
            }
            MenuRow { width: parent.width; objectName: "preview-send"; name: "send"; text: T.of("Send"); onClicked: preview.act(id => Chat.sendSticker(id)) }
            MenuRow {
                width: parent.width
                name: preview.about.favorite ? "star-off" : "star"
                text: preview.about.favorite ? T.of("Remove from favourites") : T.of("Add to favourites")
                onClicked: {
                    const like = !preview.about.favorite;
                    preview.act(id => Library.setFavorite(id, like));
                }
            }
            Repeater {
                model: preview.about.networks ?? []
                MenuRow {
                    required property var modelData
                    width: column.width
                    name: modelData.icon
                    text: T.fill("Save in {}", modelData.title)
                    onClicked: {
                        const network = modelData.id;
                        preview.act(id => Library.saveIn(id, network));
                    }
                }
            }
            MenuRow { width: parent.width; name: "trash"; ink: Theme.error; text: T.of("Delete sticker"); onClicked: preview.act(id => Library.remove(id)) }
        }
    }
}
