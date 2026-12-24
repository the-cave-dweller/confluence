// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
import QtQuick
import Confluence

// Takes back what the sync of the stickers copied, while there is something.
ActionRow {
    objectName: "sync-undo"
    visible: Library.syncCopies > 0
    tappable: true
    name: "undo"
    title: T.of("Remove the copies")
    onClicked: Ui.ask(T.of("Remove the copies?"),
        T.count("The copy made by the sync will be removed from the networks. The stickers stay in the library.",
            "The {} copies made by the sync will be removed from the networks. The stickers stay in the library.", Library.syncCopies),
        T.of("Remove the copies"), true, () => Library.undoSync())
}
