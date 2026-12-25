// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
import QtQuick
import QtQuick.Templates as Base
import Confluence

// Somebody to choose, in a list of them, or something else that is chosen there.
Base.AbstractButton {
    id: row
    property string name
    property string avatar
    property string detail
    // Instead of a picture.
    property string sign
    property bool ticks: false
    property bool ticked: false
    implicitHeight: Math.max(52, words.implicitHeight + 12)
    text: name
    Accessible.name: detail ? name + ", " + detail : name
    Accessible.role: ticks ? Accessible.CheckBox : Accessible.Button
    Accessible.checked: ticked
    background: Item {
        Rectangle {
            anchors { fill: parent; leftMargin: 6; rightMargin: 6 }
            radius: 12
            color: row.pressed ? Theme.press : row.hovered || row.visualFocus ? Theme.hover : "transparent"
        }
    }
    contentItem: Item {
        Avatar { id: face; x: 16; size: 40; anchors.verticalCenter: parent.verticalCenter; name: row.name; path: row.avatar; visible: row.sign === "" }
        Rectangle {
            anchors.fill: face
            visible: row.sign !== ""
            radius: width / 2
            color: Qt.alpha(Theme.text, 0.1)
            Icon { anchors.centerIn: parent; name: row.sign; size: 20 }
        }
        Column {
            id: words
            anchors { left: face.right; leftMargin: 12; right: parent.right; rightMargin: row.ticks ? 50 : 16; verticalCenter: parent.verticalCenter }
            Txt { width: parent.width; text: row.name; font.weight: Font.DemiBold; wrapMode: Text.NoWrap; elide: Text.ElideRight }
            Txt { visible: text !== ""; width: parent.width; text: row.detail; color: Theme.dim; font.pixelSize: Theme.small; wrapMode: Text.NoWrap; elide: Text.ElideRight }
        }
        Tick { anchors { right: parent.right; rightMargin: 18; verticalCenter: parent.verticalCenter } visible: row.ticks; on: row.ticked; radius: 11 }
    }
}
