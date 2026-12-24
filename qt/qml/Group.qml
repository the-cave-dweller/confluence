// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
import QtQuick
import Confluence

// Rows on a card, under an optional title and some words `about` them. `foot`
// are words below them.
Column {
    id: group
    property string title
    property string about
    property string foot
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
    component Words: Txt {
        visible: text !== ""
        width: parent.width
        leftPadding: 4
        rightPadding: 4
        color: Theme.dim
        font.pixelSize: Theme.small
    }
    Words { text: group.about }
    Rectangle {
        width: parent.width
        height: inner.height
        radius: 12
        color: Theme.card
        Rows { id: inner }
    }
    Words { text: group.foot }
}
