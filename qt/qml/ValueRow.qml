// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
import QtQuick
import Confluence

// A line of a group with a value, and a menu with the others there are.
ActionRow {
    id: row
    // [{value, title}]
    property var ways: []
    property var value
    signal chosen(value: var)

    tappable: true
    Accessible.role: Accessible.ComboBox
    Accessible.description: [shown.text, subtitle].filter(text => text !== "").join(", ")
    onClicked: Ui.menu(arrow, ways.map(way => ({ text: way.title, checked: way.value === value, run: () => row.chosen(way.value) })))
    Txt {
        id: shown
        width: Math.min(implicitWidth, row.width * 0.5)
        anchors.verticalCenter: parent.verticalCenter
        text: row.ways.find(way => way.value === row.value)?.title ?? ""
        color: Theme.dim
        opacity: row.greyed ? 0.6 : 1
        horizontalAlignment: Text.AlignRight
    }
    Item {
        id: arrow
        width: 28
        height: 44
        Icon { anchors.centerIn: parent; name: "down"; size: 18; color: Theme.dim; opacity: row.greyed ? 0.6 : 1 }
    }
}
