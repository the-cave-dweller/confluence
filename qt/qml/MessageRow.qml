// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
import QtQuick
import QtQuick.Templates as Base
import Confluence

// One message: the day it starts, if it does, and its bubble or line. That of an
// album has all of it, and those of its other parts take no room.
Item {
    id: row
    required property string message
    required property string kind
    required property bool outgoing
    required property string body
    required property string sender
    required property string time
    required property string day
    required property string status
    required property bool edited
    required property var reactions
    required property bool quoted
    required property string quoteWho
    required property string quoteWhat
    required property string quotePicture
    // The message a tap on the quote goes to, if any.
    required property string quoteLeads
    required property string path
    required property string thumbnail
    required property string fileState
    required property int percent
    required property string note
    required property string fileLine
    required property string fileIcon
    required property bool drawable
    required property bool animated
    required property int pictureWidth
    required property int pictureHeight
    required property string file
    required property real length
    required property var waveform
    required property string caption
    required property string who
    required property bool unheard
    required property bool played
    required property string problem
    required property bool retry
    required property string waits
    required property bool goesUp
    required property bool stoppable
    required property string quality
    required property var parts
    required property bool joined
    required property bool hasMenu
    // Whether the messages begin with it that were not read yet.
    required property bool news
    // Whether it can be answered.
    required property bool answers
    // Its place among those that one person sent in a row, and the picture and
    // the colour of that person; and the colour of who is quoted.
    required property string place
    required property string face
    required property int senderColor
    required property int quoteColor
    // It says what became of it though it is not the last of those.
    required property bool odd
    // What its first link leads to, if that is known.
    required property var card
    property int most: 760
    // How far its bubble is pulled to the side.
    property real by: 0
    readonly property alias bubble: bubble
    // The one the user asked for: it stands out for a moment.
    property bool sought: false
    // Its menu is open, or that of one of its parts.
    readonly property bool marked: Ui.marked !== "" && (Ui.marked === message || parts.some(part => part.message === Ui.marked))

    readonly property bool service: kind === "service"
    readonly property int side: Math.max(8, (width - most) / 2)
    // Whether there is room for a face beside its bubble. It stands beside the
    // last of those that belong together.
    readonly property bool faced: Chat.faces && !outgoing && !service && !joined
    readonly property int faceRoom: faced ? 32 + 6 : 0
    // Whether it is the first of those that belong together, and the last. That
    // one has the time for all of them, unless each has its own.
    readonly property bool begins: place === "single" || place === "first"
    readonly property bool ends: place === "single" || place === "last"
    readonly property bool timed: Theme.timeAlways || ends
    // Between it and the one above.
    readonly property int apart: begins ? 8 : 2
    // Where the middle is of the line with the day it starts, if it does.
    readonly property real dayLine: day !== "" ? heading.y + heading.height / 2 : -1
    height: joined ? 0 : apart + (heading.visible ? heading.height + 10 : 0) + (strip.visible ? strip.height + 6 : 0) + (service ? line.height + 6 : bubble.height)

    // Whether something at a point of it is there to be clicked.
    function takesClicks(point): bool {
        for (let at = row; at; ) {
            if (at instanceof Base.AbstractButton || at instanceof MouseArea || at instanceof SeekLine || at instanceof LinkCard || (at instanceof Text && at.linkAt(point.x, point.y) !== ""))
                return true;
            const under = at.childAt(point.x, point.y);
            if (under)
                point = at.mapToItem(under, point.x, point.y);
            at = under;
        }
        return false;
    }

    component ServiceLine: Rectangle {
        property alias text: words.text
        property alias weight: words.font.weight
        anchors.horizontalCenter: parent.horizontalCenter
        width: words.width + 24
        height: words.height + 8
        radius: Math.min(12, height / 2)
        color: Theme.plate
        border.width: 1
        border.color: Qt.alpha(Theme.onPlate, 0.13)
        Txt {
            id: words
            anchors.centerIn: parent
            width: Math.min(implicitWidth, row.width - 60)
            color: Theme.onPlate
            font.pixelSize: Theme.small
            horizontalAlignment: Text.AlignHCenter
        }
    }

    ServiceLine { id: heading; visible: row.day !== ""; y: row.apart + 4; text: row.day; weight: Font.Bold }
    // Over a picture as well there is something behind it.
    Rectangle {
        id: strip
        objectName: "news-strip"
        visible: row.news && !row.joined
        x: row.side
        y: row.apart + (heading.visible ? heading.height + 10 : 0)
        width: row.width - 2 * row.side
        height: fresh.height + 8
        radius: 8
        color: Qt.tint(Theme.background, Qt.alpha(Theme.accent, 0.12))
        Txt {
            id: fresh
            anchors { left: parent.left; right: parent.right; verticalCenter: parent.verticalCenter }
            text: T.of("Unread messages")
            color: Theme.readable(Theme.accent, parent.color)
            font.pixelSize: Theme.small
            font.weight: Font.Bold
            horizontalAlignment: Text.AlignHCenter
            wrapMode: Text.NoWrap
            elide: Text.ElideRight
        }
    }
    ServiceLine {
        id: line
        visible: row.service
        anchors.bottom: parent.bottom
        anchors.bottomMargin: 3
        text: row.service ? row.body + " · " + row.time : ""
    }
    Loader {
        objectName: "face-place"
        active: row.faced && row.ends
        anchors.bottom: parent.bottom
        x: row.side
        transform: Translate { x: row.by }
        sourceComponent: Avatar { objectName: "face"; size: 32; name: row.who; path: row.face }
    }
    Bubble {
        id: bubble
        visible: !row.service && !row.joined
        anchors.bottom: parent.bottom
        x: row.outgoing ? row.width - row.side - width : row.side + row.faceRoom
        transform: Translate { x: row.by }
        message: row
        // With a face the other side leaves less, so that the words keep theirs.
        most: Math.min(520, row.width - 2 * row.side - (row.faced ? row.faceRoom + 24 : 44))
        Rectangle {
            id: light
            anchors.fill: parent
            anchors.margins: -4
            topLeftRadius: bubble.corners[0] + 4
            topRightRadius: bubble.corners[1] + 4
            bottomLeftRadius: bubble.corners[2] + 4
            bottomRightRadius: bubble.corners[3] + 4
            color: "transparent"
            border.width: 3
            border.color: Theme.accentText
            visible: opacity > 0
            opacity: row.marked || row.sought ? 1 : 0
            Behavior on opacity {
                // It is there at once, and goes slowly.
                enabled: !row.marked && !row.sought
                NumberAnimation { duration: Motion.slow }
            }
        }
    }
}
