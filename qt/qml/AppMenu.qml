// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
import QtQuick
import QtQuick.Templates as Base
import Confluence

// A menu next to what it is about, always inside the window.
Base.Popup {
    id: menu
    property var entries: []
    property var reactions: null
    property rect target

    function show(item, list, position, row) {
        entries = list;
        reactions = row ?? null;
        const at = position ? item.mapToItem(parent, position.x, position.y) : item.mapToItem(parent, 0, 0);
        target = position ? Qt.rect(at.x, at.y, 0, 0) : Qt.rect(at.x, at.y, item.width, item.height);
        open();
    }

    parent: Base.Overlay.overlay
    modal: true
    dim: false
    focus: true
    padding: 6
    margins: 8
    // The widest entry decides.
    readonly property real wanted: {
        let most = reactions ? 6 * 46 : 0;
        for (let i = 0; i < rows.count; ++i)
            most = Math.max(most, rows.itemAt(i)?.implicitWidth ?? 0);
        return most;
    }
    width: Math.min(Math.max(200, wanted + 12), parent ? parent.width - 16 : 0)
    height: Math.min(column.implicitHeight + 12, parent ? parent.height - 16 : 0)
    x: Math.max(8, Math.min(target.x + target.width - (target.x > (parent?.width ?? 0) / 2 ? width : target.width), (parent?.width ?? 0) - width - 8))
    y: target.y + target.height + height + 8 <= (parent?.height ?? 0) ? target.y + target.height : Math.max(8, target.y - height)
    enter: Transition { NumberAnimation { property: "opacity"; from: 0; to: 1; duration: Motion.quick } }
    background: Rectangle { color: Theme.card; radius: 12; border.width: 1; border.color: Theme.line }
    contentItem: Flickable {
        contentHeight: column.implicitHeight
        clip: true
        boundsBehavior: Flickable.StopAtBounds
        Column {
            id: column
            width: parent.width
            Row {
                visible: menu.reactions !== null
                Repeater {
                    model: menu.reactions ? ["👍", "❤️", "😂", "😮", "😢", "🙏"] : []
                    Base.AbstractButton {
                        id: pick
                        required property string modelData
                        readonly property bool mine: menu.reactions?.mine === modelData
                        objectName: "reaction-pick"
                        width: 46
                        height: 46
                        Accessible.name: modelData
                        background: Rectangle {
                            radius: 23
                            color: pick.mine ? Qt.alpha(Theme.accent, 0.35) : pick.pressed ? Theme.press : pick.hovered ? Theme.hover : "transparent"
                        }
                        contentItem: Text {
                            text: pick.modelData
                            font.pixelSize: 24
                            horizontalAlignment: Text.AlignHCenter
                            verticalAlignment: Text.AlignVCenter
                        }
                        // Picking the reaction already given takes it back.
                        onClicked: {
                            const run = menu.reactions.run, emoji = mine ? "" : modelData;
                            menu.close();
                            run(emoji);
                        }
                    }
                }
            }
            Repeater {
                id: rows
                model: menu.entries
                MenuRow {
                    required property var modelData
                    objectName: "menu-entry"
                    width: column.width
                    text: modelData.text
                    name: modelData.icon ?? ""
                    chosen: modelData.checked ?? false
                    onClicked: {
                        const run = modelData.run;
                        menu.close();
                        run();
                    }
                }
            }
        }
    }
}
