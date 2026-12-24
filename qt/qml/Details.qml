// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
import QtQuick
import QtQuick.Templates as Base
import Confluence

// How far a message got, when, and what its file is.
Base.Popup {
    id: card
    // [{name, value}]
    property var lines: []

    parent: Base.Overlay.overlay
    modal: true
    focus: true
    padding: 20
    width: parent ? Math.min(360, parent.width - 32) : 0
    height: Math.min(words.height + 84 + 24, parent ? parent.height - 32 : 0)
    x: parent ? Math.round((parent.width - width) / 2) : 0
    y: parent ? Math.round((parent.height - height) / 2) : 0
    enter: Transition { NumberAnimation { property: "opacity"; from: 0; to: 1; duration: Motion.quick } }
    Base.Overlay.modal: Rectangle { color: "#80000000" }
    background: Rectangle { color: Theme.window; radius: 14; border.width: 1; border.color: Theme.line }
    contentItem: Item {
        Flickable {
            anchors { top: parent.top; left: parent.left; right: parent.right; bottom: enough.top; bottomMargin: 16 }
            contentHeight: words.height
            clip: true
            boundsBehavior: Flickable.StopAtBounds
            Column {
                id: words
                width: parent.width
                spacing: 12
                Txt {
                    width: parent.width
                    text: T.of("Details")
                    font.pixelSize: Theme.fontSize + 3
                    font.weight: Font.DemiBold
                    horizontalAlignment: Text.AlignHCenter
                }
                Repeater {
                    model: card.lines
                    Column {
                        required property var modelData
                        objectName: "detail"
                        width: words.width
                        spacing: 2
                        Txt { width: parent.width; text: modelData.name; color: Theme.dim; font.pixelSize: Theme.small }
                        Txt { width: parent.width; text: modelData.value; wrapMode: Text.Wrap }
                    }
                }
            }
        }
        TextButton {
            id: enough
            objectName: "details-close"
            anchors { left: parent.left; right: parent.right; bottom: parent.bottom }
            text: T.of("Close")
            onClicked: card.close()
        }
    }
}
