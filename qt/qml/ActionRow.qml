// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
import QtQuick
import QtQuick.Templates as Base
import Confluence

// A line of a group. With `arrow` or `tappable` the whole of it is a button.
// One that is `greyed` waits for another: nothing in it can be used, and its
// `subtitle` says what for.
Base.AbstractButton {
    id: row
    property string title
    property string subtitle
    property string name
    property bool arrow: false
    property bool tappable: arrow
    property bool greyed: false
    // The one that is chosen, in a list of them.
    property bool current: false
    // The others draw the line under them.
    property bool last: parent?.tail === row
    property color ink: Theme.text
    // Lines each text may take; without end when zero.
    property int lines: 0
    // Stands where the icon would.
    property Component lead
    default property alias ends: ends.data

    width: parent ? parent.width : 0
    implicitHeight: Math.max(56, words.implicitHeight + 20)
    enabled: !greyed
    Accessible.name: title
    Accessible.description: subtitle
    hoverEnabled: tappable
    focusPolicy: tappable ? Qt.StrongFocus : Qt.NoFocus
    background: Item {
        Rectangle {
            anchors { fill: parent; margins: 3 }
            radius: 10
            visible: row.current || row.tappable && (row.pressed || row.hovered || row.visualFocus)
            color: row.current || row.pressed ? Theme.press : Theme.hover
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
            color: row.ink
            opacity: row.greyed ? 0.4 : 1
            anchors { left: parent.left; leftMargin: 14; verticalCenter: parent.verticalCenter }
        }
        Loader {
            id: lead
            sourceComponent: row.lead
            anchors { left: parent.left; leftMargin: 14; verticalCenter: parent.verticalCenter }
        }
        Column {
            id: words
            anchors {
                left: parent.left
                leftMargin: row.lead ? lead.width + 26 : row.name ? 50 : 14
                right: ends.left
                rightMargin: 8
                verticalCenter: parent.verticalCenter
            }
            spacing: 2
            Txt { width: parent.width; text: row.title; color: row.greyed ? Theme.dim : row.ink; maximumLineCount: row.lines || 100; elide: row.lines ? Text.ElideRight : Text.ElideNone }
            Txt { width: parent.width; text: row.subtitle; visible: text !== ""; color: Theme.dim; font.pixelSize: Theme.small; maximumLineCount: row.lines || 100; elide: row.lines ? Text.ElideRight : Text.ElideNone }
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
