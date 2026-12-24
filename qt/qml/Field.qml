// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
import QtQuick
import QtQuick.Templates as Base
import Confluence

// A line to write in, as a row of a group.
Base.TextField {
    id: field
    property string label
    property bool secret: false
    property bool last: false
    readonly property bool raised: length > 0 || activeFocus

    width: parent ? parent.width : 0
    implicitHeight: 60
    leftPadding: 14
    rightPadding: 14
    topPadding: 24
    bottomPadding: 8
    color: Theme.text
    selectionColor: Theme.accent
    selectedTextColor: Theme.onAccent
    font.pixelSize: Theme.fontSize
    verticalAlignment: TextInput.AlignVCenter
    echoMode: secret ? TextInput.Password : TextInput.Normal
    inputMethodHints: secret ? Qt.ImhSensitiveData | Qt.ImhNoPredictiveText | Qt.ImhNoAutoUppercase : Qt.ImhNone
    selectByMouse: true
    Accessible.name: label
    onPressAndHold: event => edit.openAt(Qt.point(event.x, event.y))
    EditMenu { id: edit; editor: field; secret: field.secret }
    background: Item {
        Txt {
            x: 14
            y: field.raised ? 6 : (parent.height - height) / 2
            text: field.label
            color: Theme.dim
            font.pixelSize: field.raised ? Theme.small : Theme.fontSize
            wrapMode: Text.NoWrap
        }
        Rectangle {
            anchors { left: parent.left; right: parent.right; bottom: parent.bottom; leftMargin: 12; rightMargin: 12 }
            height: field.activeFocus ? 2 : 1
            visible: field.activeFocus || !field.last
            color: field.activeFocus ? Theme.accent : Theme.line
        }
    }
}
