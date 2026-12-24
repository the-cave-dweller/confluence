// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
import QtQuick
import Confluence

// Rows on a card, under an optional title.
Column {
    id: group
    property string title
    default property alias rows: inner.data

    width: parent ? parent.width : 0
    spacing: 8
    Txt {
        visible: group.title !== ""
        text: group.title
        font.weight: Font.DemiBold
        width: parent.width
        leftPadding: 4
    }
    Rectangle {
        width: parent.width
        height: inner.height
        radius: 12
        color: Theme.card
        Column {
            id: inner
            width: parent.width
        }
    }
}
