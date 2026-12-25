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
    // The time goes on the picture, or in the row of the file, when nothing is
    // written under that.
    readonly property bool stampOnPicture: pictured && message.body === "" && parts.every(isPicture)
    readonly property bool stampInRow: message.body === "" && (album ? !stampOnPicture && lastFile?.beneath === "" : media && !sound && !pictured && message.kind !== "sticker")
    readonly property var lastFile: parts.filter(part => !isPicture(part)).pop()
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
    // What a file has at least, which takes all of its bubble.
    readonly property real span: pictured || sound || !media ? 0 : width - 2 * edge
    readonly property int px: Math.round(Theme.fontSize * Theme.messageScale)
    readonly property int smallPx: Math.max(11, Math.round(Theme.small * Theme.messageScale))

    width: Math.max(content.wanted, media ? (attachment.item?.wanted ?? 0) + 2 * edge : 0, 40 + 2 * pad)
    height: content.y + content.height + (bare ? 2 : stampOnPicture && !given.active && !waits.visible && !problem.visible ? edge : 7)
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
    OtherTap {
        onTapped: point => bubble.openMenu(point.position)
    }

    Column {
        id: content
        readonly property real wanted: 2 * bubble.pad + Math.max(who.visible ? who.width : 0, quote.item?.width ?? 0,
            words.visible ? words.width : 0, card.item?.width ?? 0, given.item?.width ?? 0, stamp.visible ? stamp.width : 0, problem.visible ? problem.width : 0,
            waits.visible ? waits.width : 0)
        width: parent.width
        y: bubble.bare ? 2 : bubble.pictured && !who.visible && !quote.visible ? bubble.edge : 8
        spacing: 4

        Txt {
            id: who
            visible: text !== ""
            x: bubble.pad
            text: bubble.message.sender
            width: Math.min(implicitWidth, bubble.across)
            objectName: "sender"
            color: Theme.senderColor(bubble.message.senderColor, bubble.ground)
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
                // Of who wrote that, where it is known.
                readonly property color tone: bubble.message.quoteColor < 0 ? bubble.accent : Theme.senderColor(bubble.message.quoteColor, bubble.ground, true)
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
                    color: Qt.alpha(bubble.ink, answered.pressed ? 0.16 : answered.hovered ? 0.1 : Theme.quoteTint)
                    border.width: answered.visualFocus ? 2 : 0
                    border.color: bubble.accent
                    Rectangle { objectName: "quote-bar"; width: 3; height: parent.height; radius: 1.5; color: answered.tone }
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
                            objectName: "quote-who"
                            color: answered.tone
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
                            maximumLineCount: 2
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
        Written {
            id: words
            objectName: "words"
            readonly property bool own: ["deleted", "unsupported"].indexOf(bubble.message.kind) < 0
            visible: text !== ""
            x: bubble.pad
            written: bubble.message.body
            tappable: own
            width: Math.min(Math.ceil(implicitWidth), bubble.across)
            color: own ? bubble.ink : bubble.dim
            linkColor: bubble.accent
            font.pixelSize: bubble.px
            font.italic: bubble.message.kind === "deleted"
        }
        Loader {
            id: card
            x: bubble.pad
            active: !!bubble.message.card
            visible: active
            sourceComponent: LinkCard { holder: bubble }
        }
        Loader {
            id: given
            x: bubble.pad
            active: bubble.message.reactions.length > 0
            visible: active
            sourceComponent: Reactions { holder: bubble }
        }
        Stamp {
            id: stamp
            // Under a sound it stands beside its length.
            visible: !bubble.stampOnPicture && !bubble.stampInRow && !bubble.sound
            x: bubble.width - bubble.pad - width
            message: bubble.message
            px: bubble.smallPx
            dim: bubble.dim
            accent: bubble.accent
            failed: bubble.failed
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
