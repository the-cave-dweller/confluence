// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
import QtQuick
import QtQuick.Templates as Base
import Confluence

// A line to write in, as a row of a group.
Base.TextField {
    id: field
    property string label
    property bool secret: false
    // It takes digits.
    property bool digits: false
    // What stands before what is typed.
    property string prefix
    property bool last: false
    // The label makes room for what is typed, or for what stands before it.
    readonly property bool raised: length > 0 || activeFocus || prefix !== ""

    width: parent ? parent.width : 0
    implicitHeight: 60
    leftPadding: prefix ? before.x + Math.max(14, before.width) + 6 : 14
    rightPadding: 14
    topPadding: 24
    bottomPadding: 8
    color: Theme.text
    selectionColor: Theme.accent
    selectedTextColor: Theme.onAccent
    font.pixelSize: Theme.fontSize
    verticalAlignment: TextInput.AlignVCenter
    echoMode: secret ? TextInput.Password : TextInput.Normal
    inputMethodHints: secret ? Qt.ImhSensitiveData | Qt.ImhNoPredictiveText | Qt.ImhNoAutoUppercase : digits ? Qt.ImhDigitsOnly : Qt.ImhNone
    selectByMouse: true
    Accessible.name: label
    onPressAndHold: event => edit.openAt(Qt.point(event.x, event.y))
    EditMenu { id: edit; editor: field; secret: field.secret }
    background: Item {
        Txt {
            id: before
            objectName: "field-prefix"
            x: 14
            // Beside what is typed.
            y: field.topPadding + (parent.height - field.topPadding - field.bottomPadding - height) / 2
            text: field.prefix
            color: Theme.dim
            wrapMode: Text.NoWrap
        }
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
