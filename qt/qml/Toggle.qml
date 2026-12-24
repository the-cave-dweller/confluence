// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
import QtQuick
import QtQuick.Templates as Base
import Confluence

// Only shows `on`: whoever uses it decides what a tap does.
Base.AbstractButton {
    id: toggle
    property bool on: false
    implicitWidth: 56
    implicitHeight: 44
    opacity: enabled ? 1 : 0.4
    Accessible.role: Accessible.CheckBox
    Accessible.checked: on
    contentItem: Item {}
    background: Item {
        Rectangle {
            anchors.centerIn: parent
            width: 46
            height: 26
            radius: 13
            color: toggle.on ? Theme.accent : Qt.alpha(Theme.text, 0.25)
            border.width: toggle.visualFocus ? 2 : 0
            border.color: Theme.accentText
            Rectangle {
                x: toggle.on ? parent.width - width - 3 : 3
                anchors.verticalCenter: parent.verticalCenter
                width: 20
                height: 20
                radius: 10
                color: "#ffffff"
                Behavior on x { NumberAnimation { duration: Motion.quick } }
            }
        }
    }
}
