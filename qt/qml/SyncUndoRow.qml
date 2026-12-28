// SPDX-License-Identifier: MIT
import QtQuick
import Confluence

// Takes back what the sync of the stickers copied, while there is something.
ActionRow {
    objectName: "sync-undo"
    visible: Library.syncCopies > 0
    tappable: true
    name: "undo"
    title: T.of("Remove the copies")
    onClicked: Pack.takeBack()
}
