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
    implicitHeight: 44
    implicitWidth: label.implicitWidth + label.x + (chosen ? 42 : 14)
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
            width: Math.min(implicitWidth, row.width - x - (row.chosen ? 40 : 12))
            anchors.verticalCenter: parent.verticalCenter
            text: row.text
            color: row.ink
            wrapMode: Text.NoWrap
            elide: Text.ElideRight
        }
        Icon {
            visible: row.chosen
            anchors { right: parent.right; rightMargin: 12; verticalCenter: parent.verticalCenter }
            name: "check"
            size: 18
            color: Theme.accentText
        }
    }
}
