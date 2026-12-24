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
    readonly property bool sound: message.kind === "voice" || message.kind === "audio"
    // A sticker stands on its own, without the background of a bubble; not
    // over a picture, where what it says needs something behind it.
    readonly property bool bare: message.kind === "sticker" && message.fileState === "here" && Theme.wallpaper === ""
    // A picture or a video fills the bubble. A file that is here and cannot be
    // drawn is one like any other.
    readonly property bool pictured: message.kind === "video" || (message.kind === "image" && message.drawable)
    // The time goes on the picture when there is nothing under it.
    readonly property bool stampOnPicture: pictured && message.body === "" && message.reactions.length === 0
    readonly property color ink: bare ? Theme.onBackground : mine ? Theme.onMine : Theme.onTheirs
    // What it is written on, and the accent that reads there.
    readonly property color ground: bare ? Theme.background : mine ? Theme.mine : Theme.theirs
    readonly property color accent: bare ? Theme.backgroundAccent : mine ? Theme.mineAccent : Theme.theirsAccent
    readonly property color dim: Qt.alpha(ink, 0.68)
    readonly property color failed: Theme.readable(Theme.error, ground)
    readonly property int pad: bare ? 4 : 12
    // Around a picture. One that moves has square corners, which must not
    // stick out of the round ones of the bubble.
    readonly property int edge: !pictured ? pad : message.animated ? Math.max(3, Math.ceil(Theme.radius * 0.3)) : 3
    // The most a line of text can take, and what is attached.
    readonly property int inside: most - 2 * pad
    readonly property int room: most - 2 * edge
    // What is written under a picture or a sound does not make it wider.
    readonly property int across: (pictured || sound) && attachment.item ? attachment.width + 2 * (edge - pad) : inside
    readonly property int px: Math.round(Theme.fontSize * Theme.messageScale)
    readonly property int smallPx: Math.max(11, Math.round(Theme.small * Theme.messageScale))

    width: Math.max(content.wanted, media ? attachment.width + 2 * edge : 0, 40 + 2 * pad)
    height: content.y + content.height + (bare ? 2 : stampOnPicture && !problem.visible ? edge : 7)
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
        readonly property real wanted: 2 * bubble.pad + Math.max(who.visible ? who.width : 0, quote.item?.width ?? 0,
            words.visible ? words.width : 0, foot.visible ? foot.width : 0, problem.visible ? problem.width : 0)
        width: parent.width
        y: bubble.bare ? 2 : bubble.pictured && !who.visible && !quote.visible ? bubble.edge : 8
        spacing: 4

        Txt {
            id: who
            visible: text !== ""
            x: bubble.pad
            text: bubble.message.sender
            width: Math.min(implicitWidth, bubble.across)
            color: bubble.accent
            font.pixelSize: bubble.smallPx
            font.weight: Font.Bold
            wrapMode: Text.NoWrap
            elide: Text.ElideRight
        }
        Loader {
            id: quote
            x: bubble.pad
            active: bubble.message.quoted
            visible: active
            sourceComponent: Rectangle {
                width: Math.min(bubble.across, Math.max(quoteWho.implicitWidth, quoteWhat.implicitWidth) + 22)
                height: lines.height + 8
                radius: 5
                color: Qt.alpha(bubble.ink, 0.09)
                Rectangle { width: 3; height: parent.height; radius: 1.5; color: bubble.accent }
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
            x: bubble.edge
            active: bubble.media
            visible: active
            sourceComponent: Attachment { message: bubble.message; holder: bubble }
        }
        Txt {
            id: words
            visible: text !== ""
            x: bubble.pad
            text: bubble.message.body
            width: Math.min(Math.ceil(implicitWidth), bubble.across)
            color: ["deleted", "unsupported"].indexOf(bubble.message.kind) >= 0 ? bubble.dim : bubble.ink
            font.pixelSize: bubble.px
            font.italic: bubble.message.kind === "deleted"
        }
        Flow {
            id: foot
            // In one line, if there is room for it.
            readonly property real whole: {
                let sum = bubble.sound ? -spacing : stamp.width;
                for (let i = 0; i < chips.count; ++i)
                    sum += (chips.itemAt(i)?.width ?? 0) + spacing;
                return sum;
            }
            // Under a sound the time stands beside its length.
            visible: !bubble.stampOnPicture && (!bubble.sound || chips.count > 0)
            x: bubble.width - bubble.pad - width
            width: Math.min(bubble.across, Math.ceil(whole))
            spacing: 5
            Repeater {
                id: chips
                model: bubble.message.reactions
                Rectangle {
                    required property var modelData
                    width: chip.width + 14
                    height: bubble.smallPx + 9
                    radius: height / 2
                    color: modelData.mine ? Qt.alpha(Theme.accent, 0.45) : Qt.alpha(bubble.ink, 0.11)
                    Txt {
                        id: chip
                        anchors.centerIn: parent
                        width: Math.min(implicitWidth, bubble.across - 14)
                        text: modelData.count > 1 ? modelData.emoji + " " + modelData.count : modelData.emoji
                        color: bubble.ink
                        font.pixelSize: bubble.smallPx
                        wrapMode: Text.NoWrap
                        elide: Text.ElideRight
                    }
                }
            }
            Stamp {
                id: stamp
                visible: !bubble.sound
                message: bubble.message
                px: bubble.smallPx
                dim: bubble.dim
                accent: bubble.accent
                failed: bubble.failed
            }
        }
        // Why it was not sent.
        Column {
            id: problem
            // Beside a sound there is only room for a sign.
            readonly property bool named: bubble.sound && bubble.message.status === "failed"
            visible: named || why.text !== ""
            x: bubble.width - bubble.pad - width
            width: Math.max(named ? unsent.width : 0, why.text !== "" ? why.width : 0)
            Txt {
                id: unsent
                visible: problem.named
                anchors.right: parent.right
                text: T.of("Not sent")
                width: Math.min(Math.ceil(implicitWidth), bubble.across)
                color: bubble.failed
                font.pixelSize: bubble.smallPx
                horizontalAlignment: Text.AlignRight
            }
            Txt {
                id: why
                objectName: "problem"
                visible: text !== ""
                anchors.right: parent.right
                text: bubble.message.problem
                width: Math.min(Math.ceil(implicitWidth), bubble.across)
                color: bubble.dim
                font.pixelSize: bubble.smallPx
                horizontalAlignment: Text.AlignRight
            }
        }
    }
}
