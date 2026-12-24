// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
import QtQuick
import QtQuick.Templates as Base
import Confluence

// A column that scrolls, of a width that is easy to read.
Flickable {
    id: scroller
    default property alias rows: column.data
    property alias spacing: column.spacing
    property int most: 560
    // Few rows sit in the middle.
    property bool centered: false

    anchors.fill: parent
    contentHeight: column.height + 32
    boundsBehavior: Flickable.StopAtBounds
    clip: true
    Base.ScrollBar.vertical: Bar {}
    Column {
        id: column
        x: Math.round((scroller.width - width) / 2)
        y: scroller.centered ? Math.max(16, Math.round((scroller.height - height) / 2) - 24) : 16
        width: Math.min(scroller.width - 24, scroller.most)
        spacing: 20
    }
}
