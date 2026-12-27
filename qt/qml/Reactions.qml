// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
import QtQuick
import QtQuick.Templates as Base
import Confluence

// The reactions to a message, or to an album. A tap on one gives it too, or
// takes it back.
Flow {
    id: all
    required property var holder
    readonly property var given: holder.message.reactions
    // All of them in one line, if there is room for it.
    readonly property real whole: {
        let sum = -spacing;
        for (let i = 0; i < pills.count; ++i)
            sum += (pills.itemAt(i)?.width ?? 0) + spacing;
        return sum;
    }

    // What is new, or was given once more than its bubble knew of, pops.
    function look() {
        const counted = {};
        given.forEach((one, index) => {
            counted[one.emoji] = one.count;
            if (one.count > (holder.counted[one.emoji] ?? 0))
                pills.itemAt(index)?.pop();
        });
        holder.counted = counted;
    }
    Component.onCompleted: Qt.callLater(look)
    onGivenChanged: Qt.callLater(look)

    width: Math.min(holder.across, Math.ceil(whole))
    spacing: 4
    Repeater {
        id: pills
        // They stay as they are counted anew.
        model: all.given.length
        Base.AbstractButton {
            id: pill
            required property int index
            function pop() { pops.run(); }
            Pop { id: pops; target: pill }
            // {emoji, count, mine, picture, of}
            readonly property var one: all.given[index] ?? ({ emoji: "", count: 0, mine: false, picture: "", of: "" })
            // One of the network's own pictures. A sign stands for one that is
            // not here, and not its name.
            readonly property bool custom: one.emoji.startsWith("emoji:")
            readonly property color ink: all.holder.ink
            readonly property int px: all.holder.smallPx
            objectName: custom ? "custom-reaction" : "reaction"
            width: Math.min(face.width + 16, all.holder.across)
            // With half of the room between two lines on each side.
            height: Math.max(28, px + 14) + 4
            enabled: one.of !== ""
            Accessible.name: (custom ? T.of("Custom emoji") : one.emoji) + (one.count > 1 ? " " + one.count : "")
            Accessible.checkable: true
            Accessible.checked: one.mine
            onClicked: Chat.react(one.of, one.emoji)
            onPressAndHold: all.holder.openMenu(mapToItem(all.holder, pressX, pressY))
            // A finger gets more of it than what is seen, over what is around.
            containmentMask: Item { x: -2; y: -6; width: pill.width + 4; height: pill.height + 12 }
            HoverHandler { cursorShape: Qt.PointingHandCursor }
            background: Rectangle {
                anchors { fill: parent; topMargin: 2; bottomMargin: 2 }
                radius: height / 2
                // Under a sticker nothing else covers the pattern behind it.
                readonly property color tint: pill.one.mine ? Qt.alpha(Theme.accent, pill.pressed ? 0.45 : pill.hovered ? 0.35 : 0.25) : Qt.alpha(pill.ink, pill.pressed ? 0.2 : pill.hovered ? 0.13 : 0.08)
                color: all.holder.bare ? Qt.tint(all.holder.ground, tint) : tint
                border.width: pill.visualFocus ? 2 : pill.one.mine ? 1 : 0
                border.color: all.holder.accent
            }
            contentItem: Item {
                Row {
                    id: face
                    anchors.centerIn: parent
                    spacing: 4
                    Image {
                        objectName: "reaction-picture"
                        visible: pill.custom && pill.one.picture !== ""
                        anchors.verticalCenter: parent.verticalCenter
                        width: 18
                        height: 18
                        source: visible ? App.cover(pill.one.picture, 0) : ""
                        sourceSize: Qt.size(Math.ceil(18 * Screen.devicePixelRatio), Math.ceil(18 * Screen.devicePixelRatio))
                    }
                    Icon { visible: pill.custom && pill.one.picture === ""; anchors.verticalCenter: parent.verticalCenter; name: "emoji"; size: pill.px + 3; color: pill.ink }
                    // On some networks a reaction is any text.
                    Txt {
                        visible: !pill.custom
                        anchors.verticalCenter: parent.verticalCenter
                        width: Math.min(implicitWidth, pill.px * 9, all.holder.across - 16 - (count.visible ? count.width + 4 : 0))
                        text: pill.one.emoji
                        color: pill.ink
                        font.pixelSize: pill.px
                        wrapMode: Text.NoWrap
                        elide: Text.ElideRight
                    }
                    Txt { id: count; visible: pill.one.count > 1; anchors.verticalCenter: parent.verticalCenter; text: pill.one.count; color: pill.ink; font.pixelSize: pill.px; wrapMode: Text.NoWrap }
                }
            }
        }
    }
}
