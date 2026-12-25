// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
import QtQuick
import QtQuick.Templates as Base
import Confluence

Rectangle {
    id: bubble
    // The row it belongs to, with everything about the message.
    required property var message
    property int most: 500

    // What was sent together, each with what a bubble needs of it. Empty for one
    // message alone.
    readonly property var parts: message.parts ?? []
    readonly property bool album: parts.length > 1

    readonly property bool mine: message.outgoing
    readonly property bool media: !(message.joined ?? false) && ["image", "video", "audio", "voice", "sticker", "file"].indexOf(message.kind) >= 0
    readonly property bool sound: !album && (message.kind === "voice" || message.kind === "audio")
    // A sticker stands on its own, without the background of a bubble; not
    // over a picture, where what it says needs something behind it.
    readonly property bool bare: message.kind === "sticker" && message.fileState === "here" && Theme.wallpaper === ""
    // A picture or a video fills the bubble. A file that is here and cannot be
    // drawn is one like any other.
    function isPicture(part): bool { return part.kind === "video" || (part.kind === "image" && part.drawable); }
    readonly property bool pictured: album ? parts.some(isPicture) : isPicture(message)
    // The time goes on the picture when there is nothing under it.
    readonly property bool stampOnPicture: pictured && message.body === "" && message.reactions.length === 0 && parts.every(isPicture)
    readonly property color ink: bare ? Theme.onBackground : mine ? Theme.onMine : Theme.onTheirs
    // What it is written on, and the accent that reads there.
    readonly property color ground: bare ? Theme.background : mine ? Theme.mine : Theme.theirs
    readonly property color accent: bare ? Theme.backgroundAccent : mine ? Theme.mineAccent : Theme.theirsAccent
    readonly property color dim: Qt.alpha(ink, 0.68)
    readonly property color failed: Theme.readable(Theme.error, ground)
    readonly property int pad: bare ? 4 : 12
    // Around a picture. One that moves has square corners, which must not
    // stick out of the round ones of the bubble.
    readonly property int edge: !pictured ? pad : (album ? parts.some(part => part.animated) : message.animated) ? Math.max(3, Math.ceil(Theme.radius * 0.3)) : 3
    // The most a line of text can take, and what is attached.
    readonly property int inside: most - 2 * pad
    readonly property int room: most - 2 * edge
    // One in the list of a page, not loaded by itself.
    readonly property var list: null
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

    // `part`: whose menu it is in an album. Without it, that of the one that is
    // there, or else of the one with the words.
    function openMenu(position, part) {
        if (!message.hasMenu)
            return;
        const id = !album ? message.message
            : part || attachment.item?.partAt(mapToItem(attachment.item, position)) || (parts.find(one => one.body !== "") ?? parts[0]).message;
        const about = Chat.menuOf(id);
        Ui.menu(bubble, Acts.entriesOf(Chat, id), position, {
            sheet: true,
            message: about.message,
            reactions: about.reacts ? { mine: about.mine, run: emoji => { if (Acts.isHere(about)) Chat.react(about.message, emoji); } } : null
        });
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
            words.visible ? words.width : 0, foot.visible ? foot.width : 0, problem.visible ? problem.width : 0, waits.visible ? waits.width : 0)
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
            sourceComponent: Base.AbstractButton {
                id: answered
                readonly property bool pictured: bubble.message.quotePicture !== ""
                readonly property int beside: pictured ? 11 + 36 + 8 : 11
                objectName: "quote"
                width: Math.min(bubble.across, Math.max(quoteWho.implicitWidth, quoteWhat.implicitWidth) + beside + 11)
                height: Math.max(lines.height + 8, pictured ? 44 : 0)
                enabled: bubble.message.quoteLeads !== ""
                Accessible.name: bubble.message.quoteWho + ", " + bubble.message.quoteWhat
                onClicked: Chat.reach(bubble.message.quoteLeads)
                onPressAndHold: bubble.openMenu(mapToItem(bubble, pressX, pressY))
                // As high as a finger needs, whatever is drawn.
                containmentMask: Item { y: (answered.height - height) / 2; width: answered.width; height: Math.max(44, answered.height) }
                background: Rectangle {
                    radius: 5
                    color: Qt.alpha(bubble.ink, answered.pressed ? 0.18 : 0.09)
                    border.width: answered.visualFocus ? 2 : 0
                    border.color: bubble.accent
                    Rectangle { width: 3; height: parent.height; radius: 1.5; color: bubble.accent }
                }
                contentItem: Item {
                    Image {
                        objectName: "quote-picture"
                        visible: answered.pictured
                        x: 11
                        anchors.verticalCenter: parent.verticalCenter
                        width: 36
                        height: 36
                        source: answered.pictured ? App.cover(bubble.message.quotePicture, Math.round(5 * Screen.devicePixelRatio)) : ""
                        sourceSize: Qt.size(Math.ceil(36 * Screen.devicePixelRatio), Math.ceil(36 * Screen.devicePixelRatio))
                    }
                    Column {
                        id: lines
                        x: answered.beside
                        anchors.verticalCenter: parent.verticalCenter
                        width: parent.width - x - 8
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
                    id: given
                    required property var modelData
                    // One of the network's own pictures, which are not shown
                    // here: a sign stands for it, and not its name.
                    readonly property bool custom: modelData.emoji.startsWith("emoji:")
                    readonly property string sign: custom ? "" : modelData.emoji
                    objectName: custom ? "custom-reaction" : ""
                    width: (custom ? face.width + (chip.text ? 4 : 0) : 0) + chip.width + 14
                    height: bubble.smallPx + 9
                    radius: height / 2
                    color: modelData.mine ? Qt.alpha(Theme.accent, 0.45) : Qt.alpha(bubble.ink, 0.11)
                    Accessible.role: Accessible.StaticText
                    Accessible.name: (custom ? T.of("Custom emoji") : modelData.emoji) + (modelData.count > 1 ? " " + modelData.count : "")
                    Icon { id: face; visible: given.custom; x: 7; anchors.verticalCenter: parent.verticalCenter; name: "emoji"; size: bubble.smallPx + 2; color: bubble.ink }
                    Txt {
                        id: chip
                        x: given.width - width - 7
                        anchors.verticalCenter: parent.verticalCenter
                        width: Math.min(implicitWidth, bubble.across - 14)
                        text: [given.sign, given.modelData.count > 1 ? given.modelData.count : ""].filter(part => part !== "").join(" ")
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
        // What it waits for.
        Txt {
            id: waits
            objectName: "waits"
            visible: text !== ""
            x: bubble.width - bubble.pad - width
            text: bubble.message.waits
            width: Math.min(Math.ceil(implicitWidth), bubble.across)
            color: bubble.dim
            font.pixelSize: bubble.smallPx
            horizontalAlignment: Text.AlignRight
        }
        // That it was not sent, and why. A tap sends it again, if it can be.
        Column {
            id: problem
            visible: bubble.message.status === "failed" || why.text !== ""
            x: bubble.width - bubble.pad - width
            width: Math.max(unsent.visible ? unsent.width : 0, why.text !== "" ? why.width : 0)
            Base.AbstractButton {
                id: unsent
                objectName: "retry"
                visible: bubble.message.status === "failed"
                anchors.right: parent.right
                enabled: bubble.message.retry
                width: label.width
                height: bubble.message.retry ? Math.max(32, label.height) : label.height
                Accessible.name: label.text
                onClicked: {
                    for (const part of bubble.album ? bubble.parts : [bubble.message])
                        if (part.retry)
                            Chat.resend(part.message, false);
                }
                onPressAndHold: bubble.openMenu(mapToItem(bubble, pressX, pressY))
                containmentMask: Item { x: -12; y: (unsent.height - height) / 2; width: unsent.width + 24; height: Math.max(44, unsent.height) }
                contentItem: Item {
                    Txt {
                        id: label
                        anchors.verticalCenter: parent.verticalCenter
                        text: bubble.message.retry ? T.of("Not sent. Tap to retry") : T.of("Not sent")
                        width: Math.min(Math.ceil(implicitWidth), bubble.across)
                        color: bubble.failed
                        opacity: unsent.pressed ? 0.6 : 1
                        font.pixelSize: bubble.smallPx
                        font.weight: Font.DemiBold
                        font.underline: unsent.visualFocus
                        horizontalAlignment: Text.AlignRight
                    }
                }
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
