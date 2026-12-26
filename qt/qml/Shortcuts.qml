// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
import QtQuick
import Confluence

// The keys there are, by what they are for.
AppDialog {
    id: dialog
    title: T.of("Keyboard shortcuts")
    wide: 560
    snug: true
    within: all.contentHeight

    // What a key is called on its cap.
    component Cap: Rectangle {
        property string key
        width: Math.max(height, name.width + 14)
        height: name.height + 8
        radius: 6
        color: Theme.card
        border.width: 1
        border.color: Theme.line
        Rectangle { anchors { left: parent.left; right: parent.right; bottom: parent.bottom; leftMargin: 4; rightMargin: 4 } height: 2; radius: 1; color: Theme.line }
        Txt { id: name; anchors.centerIn: parent; text: parent.key; font.pixelSize: Theme.small; font.weight: Font.DemiBold; wrapMode: Text.NoWrap }
    }
    component Between: Txt { anchors.verticalCenter: parent?.verticalCenter; color: Theme.dim; font.pixelSize: Theme.small; wrapMode: Text.NoWrap }
    component Line: Item {
        id: line
        property string does
        // The ways to do it, each with its keys.
        property var keys: []
        // On a narrow window the words go under the keys.
        readonly property bool stacked: dialog.narrow
        objectName: "shortcut"
        width: parent.width
        height: stacked ? caps.height + 4 + words.height : Math.max(caps.height, words.height)
        Accessible.role: Accessible.ListItem
        Accessible.name: does + ": " + keys.map(way => way.join("+")).join(", ")
        Row {
            id: caps
            anchors.verticalCenter: line.stacked ? undefined : parent.verticalCenter
            spacing: 6
            Repeater {
                model: line.keys
                Row {
                    id: way
                    required property int index
                    required property var modelData
                    spacing: 6
                    Between { visible: way.index > 0; text: "/" }
                    Repeater {
                        model: way.modelData
                        Row {
                            id: one
                            required property int index
                            required property string modelData
                            spacing: 6
                            Between { visible: one.index > 0; text: "+" }
                            Cap { key: one.modelData }
                        }
                    }
                }
            }
        }
        Txt {
            id: words
            x: line.stacked ? 0 : 270
            y: line.stacked ? caps.height + 4 : (parent.height - height) / 2
            width: parent.width - x
            text: line.does
        }
    }
    component Part: Column {
        id: part
        property string title
        default property alias lines: inside.data
        width: parent.width
        spacing: 12
        Txt { text: part.title; font.weight: Font.Bold }
        Column { id: inside; width: parent.width; spacing: 10 }
    }

    Scroller {
        id: all
        most: 520
        Part {
            title: T.of("General")
            Line { does: T.of("Settings"); keys: [["Ctrl", ","]] }
            Line { does: T.of("Keyboard shortcuts"); keys: [["Ctrl", "?"]] }
            Line { does: T.of("Close the page or the panel"); keys: [["Esc"]] }
        }
        Part {
            title: T.of("Chats")
            Line { does: T.of("Search chats"); keys: [["Ctrl", "K"], ["Ctrl", "F"]] }
            Line { does: T.of("New conversation"); keys: [["Ctrl", "N"]] }
            Line { does: T.of("Previous chat"); keys: [["Alt", "↑"]] }
            Line { does: T.of("Next chat"); keys: [["Alt", "↓"]] }
            Line { does: T.of("Switch tab"); keys: [["Ctrl", "1…9"], ["Ctrl", "Tab"]] }
        }
        Part {
            title: T.of("Messages")
            Line { does: T.of("Edit the last message"); keys: [["↑"]] }
        }
    }
}
