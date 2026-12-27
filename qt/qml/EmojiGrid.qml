// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
import QtQuick
import QtQuick.Templates as Base
import Confluence

// Every emoji there is, by groups, and a field that finds them. Holding one of
// somebody offers its colours of skin.
Item {
    id: panel
    // What is looked for, with a field of whoever has it.
    property string query
    property bool own: true
    signal picked(string emoji)

    EmojiView { id: emojis; query: panel.own ? field.text : panel.query }

    SearchField {
        id: field
        objectName: "emoji-field"
        width: parent.width
        visible: panel.own
        hint: T.of("Search emoji")
    }
    ListView {
        id: groups
        y: panel.own ? 48 : 0
        width: parent.width
        height: 44
        visible: emojis.query.trim() === ""
        orientation: ListView.Horizontal
        boundsBehavior: Flickable.StopAtBounds
        clip: true
        model: emojis.groups
        // In the whole width, if they all fit.
        readonly property real each: Math.max(44, width / Math.max(1, count))
        delegate: Base.AbstractButton {
            id: group
            required property var modelData
            readonly property bool current: emojis.group === modelData.id
            objectName: "emoji-group"
            width: groups.each
            height: 44
            Accessible.name: modelData.title
            Accessible.role: Accessible.PageTab
            Accessible.selected: current
            background: Item {
                Rectangle {
                    anchors.centerIn: parent
                    width: 42
                    height: 38
                    radius: 10
                    color: group.current ? Qt.alpha(Theme.accent, 0.26) : group.pressed ? Theme.press : group.hovered || group.visualFocus ? Theme.hover : "transparent"
                }
            }
            contentItem: Text {
                text: group.modelData.sign
                font.pixelSize: 20
                horizontalAlignment: Text.AlignHCenter
                verticalAlignment: Text.AlignVCenter
            }
            onClicked: {
                emojis.group = modelData.id;
                grid.positionViewAtBeginning();
            }
        }
    }
    GridView {
        id: grid
        objectName: "emoji-grid"
        anchors { top: groups.visible ? groups.bottom : panel.own ? field.bottom : parent.top; topMargin: 4; bottom: parent.bottom }
        width: parent.width
        clip: true
        boundsBehavior: Flickable.StopAtBounds
        cellWidth: Math.floor(width / Math.max(6, Math.floor(width / 48)))
        cellHeight: 48
        model: emojis
        Base.ScrollBar.vertical: Bar {}
        delegate: Base.AbstractButton {
            id: cell
            required property string emoji
            required property string name
            objectName: "emoji-cell"
            width: grid.cellWidth
            height: grid.cellHeight
            Accessible.name: name
            property real drawn: pressed ? Motion.pressed : 1
            Behavior on drawn { NumberAnimation { duration: Motion.press } }
            background: Rectangle {
                radius: 10
                color: cell.pressed ? Theme.press : cell.hovered || cell.visualFocus ? Theme.hover : "transparent"
            }
            contentItem: Text {
                scale: cell.drawn
                text: cell.emoji
                font.pixelSize: 28
                horizontalAlignment: Text.AlignHCenter
                verticalAlignment: Text.AlignVCenter
            }
            onClicked: panel.picked(emoji)
            onPressAndHold: {
                const list = emojis.tones(emoji);
                if (list.length > 0)
                    tones.show(cell, list);
            }
        }
    }
    Txt {
        anchors.centerIn: grid
        visible: grid.count === 0
        text: T.of("No results")
        color: Theme.dim
    }

    Base.Popup {
        id: tones
        property var list: []
        function show(item, all) {
            const at = item.mapToItem(panel, 0, 0);
            list = all;
            x = Math.max(0, Math.min(at.x + item.width / 2 - width / 2, panel.width - width));
            y = at.y >= height ? at.y - height : at.y + item.height;
            open();
        }
        modal: true
        dim: false
        focus: true
        padding: 6
        width: Math.min(panel.width, list.length * 46 + 12)
        height: 60
        enter: Transition { NumberAnimation { property: "opacity"; from: 0; to: 1; duration: Motion.quick } }
        background: Rectangle { color: Theme.card; radius: 12; border.width: 1; border.color: Theme.line }
        contentItem: Row {
            Repeater {
                model: tones.list
                Base.AbstractButton {
                    id: tone
                    required property string modelData
                    objectName: "emoji-tone"
                    width: (tones.width - 12) / tones.list.length
                    height: 48
                    Accessible.name: modelData
                    background: Rectangle { radius: 10; color: tone.pressed ? Theme.press : tone.hovered || tone.visualFocus ? Theme.hover : "transparent" }
                    contentItem: Text { text: tone.modelData; font.pixelSize: 26; horizontalAlignment: Text.AlignHCenter; verticalAlignment: Text.AlignVCenter }
                    onClicked: {
                        tones.close();
                        panel.picked(modelData);
                    }
                }
            }
        }
    }
}
