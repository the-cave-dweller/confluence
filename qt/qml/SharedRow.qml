// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
import QtQuick
import Confluence

// A file or a sound on the page of shared media: who sent it and when, and the
// same player or button it has in the conversation.
Item {
    id: row
    required property string message
    required property string kind
    required property bool outgoing
    required property string sender
    required property string time
    required property string status
    required property bool edited
    required property string fileState
    required property int percent
    required property string fileLine
    required property string fileIcon
    required property string file
    required property real length
    required property var waveform
    required property string caption
    required property string who
    required property bool unheard
    required property bool played
    required property bool goesUp
    required property bool stoppable
    // {who, when, text}
    required property var about
    property MediaList list
    property int most: 760

    // What the parts of a bubble ask of theirs.
    readonly property color ink: Theme.text
    readonly property color accent: Theme.accentText
    readonly property color dim: Theme.dim
    readonly property color failed: Theme.error
    readonly property int px: Theme.fontSize
    readonly property int smallPx: Theme.small
    readonly property int room: card.width - 24
    function openMenu(position, part) {}

    objectName: "shared-row"
    height: words.height + part.height + 26
    Rectangle {
        id: card
        x: Math.round((row.width - width) / 2)
        width: Math.min(row.width - 24, row.most)
        height: row.height
        radius: 12
        color: Theme.card
    }
    Item {
        id: words
        x: card.x + 12
        y: 8
        width: card.width - 24
        height: Math.max(name.height, when.height)
        Txt { id: name; width: parent.width - when.width - 10; text: row.about.who; color: Theme.dim; font.pixelSize: Theme.small; font.weight: Font.DemiBold; wrapMode: Text.NoWrap; elide: Text.ElideRight }
        Txt { id: when; anchors.right: parent.right; text: row.about.when; color: Theme.dim; font.pixelSize: Theme.small; wrapMode: Text.NoWrap }
    }
    Loader {
        id: part
        x: card.x + 12
        anchors { top: words.bottom; topMargin: 8 }
        sourceComponent: row.kind === "file" ? file : sound
    }
    Component { id: file; FileRow { message: row; holder: row } }
    Component { id: sound; VoiceNote { message: row; holder: row } }
}
