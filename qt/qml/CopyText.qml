// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
import QtQuick
import QtQuick.Templates as Base
import Confluence

// Text that can be marked and copied.
Base.TextArea {
    id: copied
    readOnly: true
    padding: 0
    color: Theme.text
    selectionColor: Theme.accent
    selectedTextColor: Theme.onAccent
    font.pixelSize: Theme.fontSize
    textFormat: TextEdit.PlainText
    wrapMode: TextEdit.Wrap
    selectByMouse: true
    implicitHeight: contentHeight
    onPressAndHold: event => edit.openAt(Qt.point(event.x, event.y))
    EditMenu { id: edit; editor: copied }
}
