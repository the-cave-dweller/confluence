// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
import QtQuick
import QtQuick.Templates as Base
import Confluence

// Which conversation a message goes on to, of any account.
AppDialog {
    id: dialog
    // {account, chat, message}
    property var about: ({})
    title: T.of("Forward to…")
    wide: 420
    tall: 560
    onAboutToShow: Targets.open()
    onClosed: Targets.close()

    SearchField {
        id: field
        objectName: "forward-field"
        x: 12
        width: parent.width - 24
        hint: T.of("Search")
        onTextChanged: Targets.query = text
    }
    ListView {
        id: list
        anchors { top: field.bottom; topMargin: 8; left: parent.left; right: parent.right; bottom: parent.bottom }
        clip: true
        boundsBehavior: Flickable.StopAtBounds
        model: Targets
        Base.ScrollBar.vertical: Bar {}
        delegate: Base.AbstractButton {
            id: row
            required property string account
            required property string chat
            required property string name
            required property string avatar
            required property string of
            required property string networkIcon
            objectName: "forward-row"
            width: list.width
            height: Math.max(56, words.height + 12)
            Accessible.name: of ? name + ", " + of : name
            background: Item {
                Rectangle {
                    anchors { fill: parent; leftMargin: 6; rightMargin: 6 }
                    radius: 12
                    color: row.pressed ? Theme.press : row.hovered || row.visualFocus ? Theme.hover : "transparent"
                }
            }
            contentItem: Item {
                Avatar { id: face; x: 16; size: 36; anchors.verticalCenter: parent.verticalCenter; name: row.name; path: row.avatar }
                Column {
                    id: words
                    anchors { left: face.right; leftMargin: 12; right: mark.left; rightMargin: 12; verticalCenter: parent.verticalCenter }
                    Txt { width: parent.width; text: row.name; font.weight: Font.DemiBold; wrapMode: Text.NoWrap; elide: Text.ElideRight }
                    Txt { visible: text !== ""; width: parent.width; text: row.of; color: Theme.dim; font.pixelSize: Theme.small; wrapMode: Text.NoWrap; elide: Text.ElideRight }
                }
                Icon { id: mark; anchors { right: parent.right; rightMargin: 20; verticalCenter: parent.verticalCenter } name: row.networkIcon; size: 18; color: Theme.dim }
            }
            onClicked: {
                Chat.forward(dialog.about.account, dialog.about.chat, dialog.about.message, account, chat);
                dialog.close();
            }
        }
    }
    Txt {
        anchors.centerIn: list
        visible: list.count === 0
        text: T.of("No results")
        color: Theme.dim
    }
}
