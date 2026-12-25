// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
import QtQuick
import Confluence

// A line of a group with a few ways to choose from under its title. One that is
// `greyed` waits for another, and its `subtitle` says what for.
Item {
    id: row
    property string title
    property string subtitle
    property alias name: choices.name
    property alias ways: choices.ways
    property alias current: choices.current
    property bool greyed: false
    // The others draw the line under them.
    property bool last: false
    signal chosen(string id)

    enabled: !greyed

    width: parent ? parent.width : 0
    height: column.height + 22
    Column {
        id: column
        anchors { left: parent.left; right: parent.right; leftMargin: 8; rightMargin: 8 }
        y: 12
        spacing: 8
        Column {
            width: parent.width
            leftPadding: 6
            spacing: 2
            Txt { width: parent.width - 12; text: row.title; color: row.greyed ? Theme.dim : Theme.text }
            Txt { objectName: "choice-subtitle"; width: parent.width - 12; text: row.subtitle; visible: text !== ""; color: Theme.dim; font.pixelSize: Theme.small }
        }
        Choices {
            id: choices
            width: parent.width
            opacity: row.greyed ? 0.4 : 1
            onChosen: id => row.chosen(id)
        }
    }
    Rectangle {
        visible: !row.last
        anchors { left: parent.left; right: parent.right; bottom: parent.bottom; leftMargin: 12; rightMargin: 12 }
        height: 1
        color: Theme.line
    }
}
