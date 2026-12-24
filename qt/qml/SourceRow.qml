// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
import QtQuick
import Confluence

// The networks stickers come from, one of them chosen.
ListView {
    id: row
    required property var view
    height: 44
    orientation: ListView.Horizontal
    boundsBehavior: Flickable.StopAtBounds
    clip: true
    model: view.sources
    delegate: IconButton {
        required property var modelData
        objectName: "sticker-source"
        name: modelData.icon
        text: modelData.title
        checked: row.view.source === modelData.id
        onClicked: row.view.source = modelData.id
    }
}
