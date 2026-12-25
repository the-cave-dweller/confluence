// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
import QtQuick
import QtQuick.Templates as Base
import Confluence

Base.TextField {
    id: field
    property string hint
    implicitHeight: 44
    leftPadding: 42
    rightPadding: 44
    color: Theme.text
    selectionColor: Theme.accent
    selectedTextColor: Theme.onAccent
    font.pixelSize: Theme.fontSize
    verticalAlignment: TextInput.AlignVCenter
    inputMethodHints: Qt.ImhNoPredictiveText
    selectByMouse: true
    Accessible.name: hint
    onPressAndHold: event => edit.openAt(Qt.point(event.x, event.y))
    EditMenu { id: edit; editor: field }
    background: Rectangle {
        radius: 12
        color: Theme.card
        border.width: 1
        border.color: field.activeFocus ? Theme.accent : Theme.line
        Icon { name: "search"; size: 18; color: Theme.dim; x: 13; anchors.verticalCenter: parent.verticalCenter }
        Txt {
            visible: field.length === 0 && !field.preeditText
            x: 42
            anchors.verticalCenter: parent.verticalCenter
            text: field.hint
            color: Theme.dim
            // Long words get smaller before they are cut.
            fontSizeMode: Text.HorizontalFit
            minimumPixelSize: Theme.small
            wrapMode: Text.NoWrap
            width: parent.width - x - 8
            elide: Text.ElideRight
        }
    }
    IconButton {
        visible: field.length > 0
        anchors.right: parent.right
        name: "close"
        size: 16
        text: T.of("Clear the text")
        onClicked: field.clear()
    }
}
