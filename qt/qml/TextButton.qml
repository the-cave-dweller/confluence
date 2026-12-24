// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
import QtQuick
import QtQuick.Templates as Base
import Confluence

Base.Button {
    id: button
    property bool suggested: false
    property bool destructive: false
    // Without a background until it is touched.
    property bool plain: false
    property string name
    readonly property color ink: suggested ? Theme.onAccent : destructive ? (plain ? Theme.error : "#ffffff") : plain ? Theme.accentText : Theme.text

    implicitHeight: 44
    implicitWidth: Math.max(64, row.implicitWidth + 36)
    opacity: enabled ? 1 : 0.4
    contentItem: Item {
        Row {
            id: row
            anchors.centerIn: parent
            spacing: 8
            Icon {
                visible: button.name !== ""
                name: button.name
                size: 20
                color: button.ink
                anchors.verticalCenter: parent.verticalCenter
            }
            Txt {
                text: button.text
                color: button.ink
                font.weight: Font.DemiBold
                wrapMode: Text.NoWrap
                elide: Text.ElideRight
                width: Math.min(implicitWidth, button.width - 20 - (button.name ? 28 : 0))
                anchors.verticalCenter: parent.verticalCenter
            }
        }
    }
    background: Rectangle {
        radius: height / 2
        color: button.suggested ? Theme.accent : button.plain ? "transparent" : button.destructive ? "#c01c28" : Theme.press
        border.width: button.visualFocus ? 2 : 0
        border.color: Theme.accentText
        Rectangle {
            anchors.fill: parent
            radius: parent.radius
            visible: button.pressed || button.hovered
            color: button.pressed ? Theme.press : Theme.hover
        }
    }
}
