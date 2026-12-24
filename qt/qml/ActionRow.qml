// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
import QtQuick
import QtQuick.Templates as Base
import Confluence

// A line of a group. With `arrow` or `tappable` the whole of it is a button.
Base.AbstractButton {
    id: row
    property string title
    property string subtitle
    property string name
    property bool arrow: false
    property bool tappable: arrow
    // The others draw the line under them.
    property bool last: false
    default property alias ends: ends.data

    width: parent ? parent.width : 0
    implicitHeight: Math.max(56, words.implicitHeight + 20)
    Accessible.name: title
    hoverEnabled: tappable
    focusPolicy: tappable ? Qt.StrongFocus : Qt.NoFocus
    background: Item {
        Rectangle {
            anchors { fill: parent; margins: 3 }
            radius: 10
            visible: row.tappable && (row.pressed || row.hovered || row.visualFocus)
            color: row.pressed ? Theme.press : Theme.hover
        }
        Rectangle {
            visible: !row.last
            anchors { left: parent.left; right: parent.right; bottom: parent.bottom; leftMargin: 12; rightMargin: 12 }
            height: 1
            color: Theme.line
        }
    }
    contentItem: Item {
        Icon {
            visible: row.name !== ""
            name: row.name
            anchors { left: parent.left; leftMargin: 14; verticalCenter: parent.verticalCenter }
        }
        Column {
            id: words
            anchors {
                left: parent.left
                leftMargin: row.name ? 50 : 14
                right: ends.left
                rightMargin: 8
                verticalCenter: parent.verticalCenter
            }
            spacing: 2
            Txt { width: parent.width; text: row.title }
            Txt { width: parent.width; text: row.subtitle; visible: text !== ""; color: Theme.dim; font.pixelSize: Theme.small }
        }
        Row {
            id: ends
            anchors { right: parent.right; rightMargin: row.arrow ? 34 : 8; verticalCenter: parent.verticalCenter }
        }
        Icon {
            visible: row.arrow
            name: "next"
            size: 18
            color: Theme.dim
            anchors { right: parent.right; rightMargin: 12; verticalCenter: parent.verticalCenter }
        }
    }
}
