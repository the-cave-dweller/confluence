// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
import QtQuick
import QtQuick.Templates as Base
import Confluence

// An entry of a menu.
Base.AbstractButton {
    id: row
    property string name
    property bool chosen: false
    property color ink: Theme.text
    // Higher at the foot of the window, where the thumb is.
    property bool tall: false
    // It leads to more of them.
    property bool leads: false
    implicitHeight: Math.max(tall ? 52 : 44, label.height + 16)
    implicitWidth: Math.ceil(label.implicitWidth) + label.x + (chosen || leads ? 42 : 14)
    background: Rectangle {
        radius: 8
        color: row.pressed ? Theme.press : row.hovered || row.visualFocus ? Theme.hover : "transparent"
    }
    contentItem: Item {
        Icon {
            x: 12
            anchors.verticalCenter: parent.verticalCenter
            size: 20
            visible: row.name !== ""
            name: row.name
            color: row.ink
        }
        Txt {
            id: label
            x: row.name ? 44 : 14
            width: Math.min(Math.ceil(implicitWidth), row.width - x - (row.chosen || row.leads ? 40 : 12))
            anchors.verticalCenter: parent.verticalCenter
            text: row.text
            color: row.ink
            // One that is too long for a phone goes on in a second line.
            wrapMode: Text.WordWrap
            maximumLineCount: 2
            elide: Text.ElideRight
        }
        Icon {
            visible: row.chosen || row.leads
            anchors { right: parent.right; rightMargin: 12; verticalCenter: parent.verticalCenter }
            name: row.leads ? "next" : "check"
            size: 18
            color: row.leads ? Theme.dim : Theme.accentText
        }
    }
}
