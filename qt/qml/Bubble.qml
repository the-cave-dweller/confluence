// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
import QtQuick
import Confluence

Rectangle {
    id: bubble
    // The row it belongs to, with everything about the message.
    required property var message
    property int most: 500

    readonly property bool mine: message.outgoing
    readonly property bool media: ["image", "video", "audio", "voice", "sticker", "file"].indexOf(message.kind) >= 0
    // A sticker stands on its own, without the background of a bubble.
    readonly property bool bare: message.kind === "sticker" && message.path !== "" && message.fetchText === ""
    readonly property color ink: bare ? (plated ? Theme.text : Theme.onBackground) : mine ? Theme.onMine : Theme.onTheirs
    // Over a picture, what a bare sticker says needs something behind it.
    readonly property bool plated: bare && Theme.wallpaper !== ""
    // Colours of the user's own: the accent might not be readable on them.
    readonly property bool tinted: bare ? !plated && Theme.look.background !== undefined
        : (mine ? Theme.look.bubble_mine : Theme.look.bubble_theirs) !== undefined
    component Plate: Rectangle {
        anchors { fill: parent; leftMargin: -7; rightMargin: -7; topMargin: -2; bottomMargin: -2 }
        z: -1
        radius: 9
        visible: bubble.plated
        color: Qt.alpha(Theme.card, 0.92)
    }
    readonly property color dim: Qt.alpha(ink, 0.68)
    readonly property int inside: most - 2 * pad
    readonly property int pad: bare ? 4 : 12
    readonly property int px: Math.round(Theme.fontSize * Theme.messageScale)
    readonly property int smallPx: Math.max(11, Math.round(Theme.small * Theme.messageScale))

    width: Math.max(content.wanted, 40) + 2 * pad
    height: content.height + (bare ? 4 : 15)
    color: bare ? "transparent" : mine ? Theme.mine : Theme.theirs
    radius: Theme.radius
    bottomLeftRadius: mine ? Theme.radius : Theme.tail
    bottomRightRadius: mine ? Theme.tail : Theme.radius
    objectName: "bubble"

    function openMenu(position) {
        if (!message.hasMenu)
            return;
        const id = message.message, about = Chat.menuOf(id);
        const entries = [{ text: T.of("Reply"), icon: "reply", run: () => Chat.replyTo(id) }];
        if (about.text)
            entries.push({ text: T.of("Copy"), icon: "copy", run: () => App.copy(about.text) });
        for (const place of about.keep)
            entries.push({ text: place.title, icon: place.icon, run: () => Chat.saveSticker(id, place.network) });
        Ui.menu(bubble, entries, position, { mine: about.mine, run: emoji => Chat.react(id, emoji) });
    }

    TapHandler {
        acceptedButtons: Qt.LeftButton
        onLongPressed: bubble.openMenu(point.position)
    }
    TapHandler {
        acceptedButtons: Qt.RightButton
        onTapped: point => bubble.openMenu(point.position)
    }

    Column {
        id: content
        readonly property real wanted: Math.max(who.visible ? who.width : 0, quote.item?.width ?? 0, attachment.item?.width ?? 0,
            words.visible ? words.width : 0, foot.width)
        x: bubble.pad
        y: bubble.bare ? 2 : 8
        spacing: 4

        Txt {
            id: who
            visible: text !== ""
            text: bubble.message.sender
            width: Math.min(implicitWidth, bubble.inside)
            color: bubble.tinted ? bubble.ink : Theme.accentText
            font.pixelSize: bubble.smallPx
            font.weight: Font.Bold
            wrapMode: Text.NoWrap
            elide: Text.ElideRight
            Plate {}
        }
        Loader {
            id: quote
            active: bubble.message.quoted
            visible: active
            sourceComponent: Rectangle {
                width: Math.min(bubble.inside, Math.max(quoteWho.implicitWidth, quoteWhat.implicitWidth) + 22)
                height: lines.height + 8
                radius: 5
                color: Qt.alpha(bubble.ink, 0.09)
                Rectangle { width: 3; height: parent.height; radius: 1.5; color: bubble.mine || bubble.tinted ? bubble.ink : Theme.accentText }
                Column {
                    id: lines
                    x: 11
                    y: 4
                    width: parent.width - 19
                    Txt {
                        id: quoteWho
                        visible: text !== ""
                        width: parent.width
                        text: bubble.message.quoteWho
                        color: bubble.ink
                        font.pixelSize: bubble.smallPx
                        font.weight: Font.Bold
                        wrapMode: Text.NoWrap
                        elide: Text.ElideRight
                    }
                    Txt {
                        id: quoteWhat
                        width: parent.width
                        text: bubble.message.quoteWhat
                        color: bubble.ink
                        font.pixelSize: bubble.smallPx
                        wrapMode: Text.NoWrap
                        elide: Text.ElideRight
                    }
                }
            }
        }
        Loader {
            id: attachment
            active: bubble.media
            visible: active
            sourceComponent: Attachment { message: bubble.message; holder: bubble }
        }
        Txt {
            id: words
            visible: text !== ""
            text: bubble.message.body
            width: Math.min(Math.ceil(implicitWidth), bubble.inside)
            color: ["deleted", "unsupported"].indexOf(bubble.message.kind) >= 0 ? bubble.dim : bubble.ink
            font.pixelSize: bubble.px
            font.italic: bubble.message.kind === "deleted"
        }
        Item {
            id: foot
            width: Math.min(bubble.inside, marks.implicitWidth)
            height: marks.height
            Item {
                x: marks.x
                width: marks.width
                height: marks.height
                Plate {}
            }
            Flow {
                id: marks
                x: bubble.width - 2 * bubble.pad - width
                width: Math.min(bubble.inside, chips.implicitWidth + (chips.visible ? 6 : 0) + stamp.width)
                spacing: 6
                Row {
                    id: chips
                    spacing: 4
                    visible: bubble.message.reactions.length > 0
                    Repeater {
                        model: bubble.message.reactions
                        Rectangle {
                            required property var modelData
                            width: chip.implicitWidth + 14
                            height: bubble.smallPx + 9
                            radius: height / 2
                            color: modelData.mine ? Qt.alpha(Theme.accent, 0.45) : Qt.alpha(bubble.ink, 0.11)
                            Txt {
                                id: chip
                                anchors.centerIn: parent
                                text: modelData.count > 1 ? modelData.emoji + " " + modelData.count : modelData.emoji
                                color: bubble.ink
                                font.pixelSize: bubble.smallPx
                                wrapMode: Text.NoWrap
                            }
                        }
                    }
                }
                Row {
                    id: stamp
                    spacing: 5
                    Txt {
                        text: (bubble.message.edited ? T.of("edited") + " · " : "") + bubble.message.time
                        color: bubble.dim
                        font.pixelSize: bubble.smallPx
                        wrapMode: Text.NoWrap
                    }
                    Txt {
                        readonly property var signs: ({ pending: "◷", sent: "✓", delivered: "✓✓", read: "✓✓", failed: "⚠ " + T.of("Not sent") })
                        visible: text !== ""
                        text: signs[bubble.message.status] ?? ""
                        color: bubble.message.status === "failed" && !bubble.tinted ? Theme.error
                            : bubble.message.status === "read" ? (bubble.tinted ? bubble.ink : Theme.accentText)
                            : bubble.message.status === "failed" ? bubble.ink : bubble.dim
                        font.pixelSize: bubble.smallPx
                        font.letterSpacing: text === "✓✓" ? -4 : 0
                        rightPadding: text === "✓✓" ? 4 : 0
                        font.weight: bubble.message.status === "read" ? Font.Bold : Font.Normal
                        wrapMode: Text.NoWrap
                    }
                }
            }
        }
    }
}
