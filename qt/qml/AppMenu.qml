// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
import QtQuick
import QtQuick.Templates as Base
import Confluence

// A menu next to what it is about, always inside the window, or at the foot of
// it where it is narrow and a thumb has to reach it.
Base.Popup {
    id: menu
    property var entries: []
    property var reactions: null
    property rect target
    property rect about
    property bool lifts: false
    // Of a message, and at the foot of the window.
    property string message
    property bool sheet: false
    // Those of an entry, in the place of the first ones.
    property var inner: null
    // Where it was before those of an entry took their place: it stays there.
    property real held: 0
    readonly property int across: parent?.width ?? 0
    readonly property int down: parent?.height ?? 0

    function show(item, list, position, more) {
        entries = list;
        next = null;
        inner = null;
        reactions = more.reactions ?? null;
        message = more.message ?? "";
        sheet = (more.sheet ?? false) && Ui.host.narrow;
        const at = position ? item.mapToItem(parent, position.x, position.y) : item.mapToItem(parent, 0, 0);
        target = position ? Qt.rect(at.x, at.y, 0, 0) : Qt.rect(at.x, at.y, item.width, item.height);
        page.contentY = 0;
        const top = item.mapToItem(parent, 0, 0).y;
        about = Qt.rect(0, top, item.width, item.height);
        open();
        Ui.marked = message;
        Ui.about = more.chat ?? "";
        lifts = sheet && message !== "";
        settle();
    }
    // What it is about stays in sight above it, as far as there is room.
    function settle() {
        if (lifts && inner === null)
            Ui.lift = Math.max(0, Math.min(about.y + about.height + 12 - (down - height), about.y - 72));
    }
    onHeightChanged: settle()
    function pick(entry) {
        if (entry.stays) {
            entry.run();
            return;
        }
        if (entry.entries) {
            held = y;
            inner = entry.entries;
            page.contentY = 0;
            return;
        }
        finish(entry.run);
    }
    // What was picked is done once the menu has gone: it gives the keyboard
    // back to who had it, and what is done may take it.
    property var next: null
    function finish(run) {
        next = run;
        close();
    }
    onClosed: {
        const run = next;
        next = null;
        if (run)
            run();
    }
    onAboutToHide: {
        lifts = false;
        Ui.marked = "";
        Ui.about = "";
        Ui.lift = 0;
    }

    parent: Base.Overlay.overlay
    modal: true
    dim: sheet
    Base.Overlay.modal: Rectangle { color: "#59000000" }
    focus: true
    padding: 6
    margins: sheet ? 0 : 8
    // The widest entry decides.
    readonly property real wanted: {
        let most = reactions ? 7 * 46 : 0;
        for (let i = 0; i < rows.count; ++i)
            most = Math.max(most, rows.itemAt(i)?.implicitWidth ?? 0);
        return most;
    }
    // Of the way it comes up from the foot.
    property real risen: 1
    width: sheet ? across : Math.min(Math.max(200, wanted + 12), across - 16)
    height: Math.min(column.implicitHeight + 12, sheet ? Math.round(down * 0.85) : down - 16)
    x: sheet ? 0 : Math.max(8, Math.min(target.x + target.width - (target.x > across / 2 ? width : target.width), across - width - 8))
    y: sheet ? Math.round(down - height * risen) : inner !== null ? held : target.y + target.height + height + 8 <= down ? target.y + target.height : Math.max(8, target.y - height)
    enter: Transition {
        NumberAnimation { property: "opacity"; from: menu.sheet ? 1 : 0; to: 1; duration: Motion.quick }
        NumberAnimation { target: menu; property: "risen"; from: menu.sheet ? 0 : 1; to: 1; duration: Motion.normal; easing.type: Easing.OutCubic }
    }
    exit: Transition {
        enabled: menu.sheet
        NumberAnimation { target: menu; property: "risen"; to: 0; duration: Motion.quick; easing.type: Easing.InCubic }
    }
    background: Rectangle {
        color: Theme.card
        radius: 12
        bottomLeftRadius: menu.sheet ? 0 : radius
        bottomRightRadius: menu.sheet ? 0 : radius
        border.width: menu.sheet ? 0 : 1
        border.color: Theme.line
    }
    contentItem: Flickable {
        id: page
        objectName: menu.sheet ? "menu-sheet" : "menu"
        contentHeight: column.implicitHeight
        clip: true
        boundsBehavior: Flickable.StopAtBounds
        Column {
            id: column
            width: parent.width
            Row {
                id: faces
                readonly property int each: Math.min(menu.sheet ? 48 : 46, Math.floor(column.width / 7))
                visible: menu.reactions !== null && menu.inner === null
                anchors.horizontalCenter: parent.horizontalCenter
                spacing: menu.sheet ? Math.min(12, Math.floor((column.width - 7 * each) / 6)) : 0
                bottomPadding: 4
                Repeater {
                    model: menu.reactions ? ["👍", "❤️", "😂", "😮", "😢", "🙏"] : []
                    Base.AbstractButton {
                        id: pick
                        required property string modelData
                        readonly property bool mine: menu.reactions?.mine === modelData
                        property real drawn: pressed ? Motion.pressed : 1
                        Behavior on drawn { NumberAnimation { duration: Motion.press } }
                        objectName: "reaction-pick"
                        width: faces.each
                        height: 48
                        Accessible.name: modelData
                        background: Item {
                            Rectangle {
                                anchors.centerIn: parent
                                width: Math.min(parent.width, 46)
                                height: width
                                radius: width / 2
                                color: pick.mine ? Qt.alpha(Theme.accent, 0.35) : pick.pressed ? Theme.press : pick.hovered || pick.visualFocus ? Theme.hover : "transparent"
                            }
                        }
                        contentItem: Text {
                            scale: pick.drawn
                            text: pick.modelData
                            font.pixelSize: menu.sheet ? 27 : 24
                            horizontalAlignment: Text.AlignHCenter
                            verticalAlignment: Text.AlignVCenter
                        }
                        // Picking the one that is given already takes it back.
                        onClicked: {
                            const run = menu.reactions.run, emoji = modelData;
                            menu.finish(() => run(emoji));
                        }
                    }
                }
                IconButton {
                    objectName: "reaction-more"
                    width: faces.each
                    height: 48
                    name: "plus"
                    text: T.of("More reactions")
                    onClicked: {
                        const run = menu.reactions.run;
                        menu.finish(() => Ui.emoji(run));
                    }
                }
            }
            MenuRow {
                objectName: "menu-back"
                visible: menu.inner !== null
                width: column.width
                tall: menu.sheet
                text: T.of("Back")
                name: "back"
                onClicked: menu.inner = null
            }
            Repeater {
                id: rows
                model: menu.inner ?? menu.entries
                MenuRow {
                    required property var modelData
                    objectName: "menu-entry"
                    width: column.width
                    tall: menu.sheet
                    text: modelData.text
                    name: modelData.icon ?? ""
                    chosen: modelData.checked ?? false
                    leads: modelData.entries !== undefined
                    ink: modelData.danger ? Theme.error : Theme.text
                    onClicked: menu.pick(modelData)
                }
            }
        }
    }
}
