// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
import QtQuick
import QtQuick.Templates as Base
import Confluence

// One of the choices in `NetworkTabs`. What is seen of it is smaller than what
// a finger has to hit.
Base.AbstractButton {
    id: button
    property bool current: false
    property string name
    property int count: 0
    // How high the visible part is.
    property int face: 32
    // How far it is from its place in the line, over other buttons.
    property real shift: 0

    transform: Translate { x: button.shift }
    implicitHeight: 44
    implicitWidth: Math.max(44, row.width + 24)
    Accessible.name: count > 0 ? text + ", " + count : text
    background: Item {
        Rectangle {
            visible: button.shift < 0
            anchors.fill: parent
            color: Theme.window
        }
        Rectangle {
            anchors { left: parent.left; right: parent.right; leftMargin: 2; rightMargin: 2; verticalCenter: parent.verticalCenter }
            height: button.face
            radius: height / 2
            color: button.current ? Qt.alpha(Theme.accent, 0.24) : button.pressed ? Theme.press : button.hovered ? Theme.hover : "transparent"
            border.width: button.visualFocus ? 2 : 0
            border.color: Theme.accentText
        }
    }
    contentItem: Item {
        Row {
            id: row
            anchors.centerIn: parent
            spacing: 6
            Icon {
                visible: button.name !== ""
                anchors.verticalCenter: parent.verticalCenter
                name: button.name
                size: 18
                color: button.current ? Theme.accentText : Theme.text
            }
            Txt {
                anchors.verticalCenter: parent.verticalCenter
                width: Math.min(implicitWidth, 180)
                text: button.text
                font.pixelSize: button.face < 32 ? Theme.small : Theme.fontSize
                wrapMode: Text.NoWrap
                elide: Text.ElideRight
            }
            CountBadge { anchors.verticalCenter: parent.verticalCenter; count: button.count }
        }
    }
}
