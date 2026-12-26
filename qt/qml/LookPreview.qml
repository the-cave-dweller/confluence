// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
import QtQuick
import Confluence

// A few messages as a conversation has them: what is chosen for the look is seen
// on them at once. Nothing in it can be touched.
Item {
    id: preview
    height: 180
    enabled: false

    // One with everything that a bubble asks of a message.
    function sample(more): var {
        const at = new Date();
        at.setHours(12, 30);
        return Object.assign({ message: "", kind: "text", outgoing: false, body: "", sender: "", who: "Ana", face: "", senderColor: 3, status: "", edited: false,
            time: Qt.formatTime(at, "HH:mm"), begins: true, ends: true, timed: true, reactions: [], quoted: false, quoteWho: "", quoteWhat: "",
            quotePicture: "", quoteLeads: "", quoteColor: -1, fileState: "here", file: "", drawable: false, animated: false, problem: "", retry: false, waits: "",
            hasMenu: false, unheard: false, played: false, percent: 0, note: "", stoppable: false, goesUp: false, parts: [], joined: false, card: null }, more);
    }

    Item {
        anchors.fill: parent
        clip: true
        Rectangle { anchors.fill: parent; color: Theme.background }
        ChatGround { anchors.fill: parent; pattern: "look-pattern" }
        Column {
            id: messages
            readonly property int room: width
            readonly property int most: Math.min(520, room - 44)
            x: 12
            width: parent.width - 24
            // Of a larger text it is the end that is seen, as in a conversation.
            y: Math.min(6, parent.height - height - 6)
            spacing: 4
            // The day is beside the first of them, or over it where that is as wide
            // as the conversation.
            Item {
                readonly property bool beside: answer.width + 8 + day.width <= width
                width: parent.width
                height: answer.y + answer.height
                ServiceLine {
                    id: day
                    anchors.horizontalCenterOffset: parent.beside ? Math.max(0, answer.width + 8 - (parent.width - width) / 2) : 0
                    text: T.of("Today")
                    weight: Font.Bold
                }
                Bubble {
                    id: answer
                    y: parent.beside ? 0 : day.height + 4
                    most: messages.most
                    message: preview.sample({ sender: "Ana", body: T.of("Yes! What should I bring?"), quoted: true, quoteWho: T.of("You"), quoteWhat: T.of("Are you coming on Saturday?"),
                        ends: false, timed: Theme.timeAlways })
                }
            }
            // Side by side, with fewer bars where there is less room, for as long as
            // both of them fit.
            Item {
                id: closing
                // The least that a voice message takes: its button, a few bars and
                // a picture.
                readonly property int least: 44 + 80 + 40 + 2 * 8 + 2 * 12
                readonly property int beside: messages.room - least - 8
                readonly property bool together: Math.max(word.advanceWidth, time.advanceWidth + 4 + cake.smallPx * 1.6) + 2 * cake.pad + 2 <= beside
                width: parent.width
                height: together ? Math.max(heard.height, cake.height) : heard.height + 4 + cake.height
                TextMetrics { id: word; text: cake.message.body; font.family: Qt.application.font.family; font.pixelSize: cake.px }
                TextMetrics { id: time; text: cake.message.time; font.family: Qt.application.font.family; font.pixelSize: cake.smallPx }
                Bubble {
                    id: heard
                    anchors.top: parent.top
                    most: Math.min(messages.most, closing.together ? messages.room - cake.width - 8 : messages.room)
                    message: preview.sample({ kind: "voice", length: 7000, caption: App.clock(7000), begins: false,
                        waveform: Array.from({ length: 40 }, (none, at) => Math.round(45 + 35 * Math.sin(at * 0.9) * Math.cos(at * 0.23))) })
                }
                Bubble {
                    id: cake
                    anchors { right: parent.right; bottom: parent.bottom }
                    most: closing.together ? Math.min(messages.most, closing.beside) : messages.most
                    message: preview.sample({ outgoing: true, body: T.of("Cake!"), status: "read" })
                }
            }
        }
    }
    // The corners are round: this covers what is out of them.
    Rectangle {
        anchors { fill: parent; margins: -12 }
        radius: 24
        color: "transparent"
        border.width: 12
        border.color: Theme.window
    }
}
