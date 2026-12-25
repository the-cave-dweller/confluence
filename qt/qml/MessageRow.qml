// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
import QtQuick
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
    property int most: 760
    // The one the user asked for: it stands out for a moment.
    property bool sought: false
    // Its menu is open, or that of one of its parts.
    readonly property bool marked: Ui.marked !== "" && (Ui.marked === message || parts.some(part => part.message === Ui.marked))

    readonly property bool service: kind === "service"
    readonly property int side: Math.max(8, (width - most) / 2)
    // Between it and the one above.
    readonly property int apart: 6
    height: joined ? 0 : apart + (heading.visible ? heading.height + 10 : 0) + (service ? line.height + 6 : bubble.height)

    component ServiceLine: Rectangle {
        property alias text: words.text
        anchors.horizontalCenter: parent.horizontalCenter
        width: words.width + 22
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

    ServiceLine { id: heading; visible: row.day !== ""; y: row.apart + 4; text: row.day }
    ServiceLine {
        id: line
        visible: row.service
        anchors.bottom: parent.bottom
        anchors.bottomMargin: 3
        text: row.service ? row.body + " · " + row.time : ""
    }
    Bubble {
        id: bubble
        visible: !row.service && !row.joined
        anchors.bottom: parent.bottom
        x: row.outgoing ? row.width - row.side - width : row.side
        message: row
        most: Math.min(520, row.width - 2 * row.side - 44)
        Rectangle {
            id: light
            anchors.fill: parent
            anchors.margins: -4
            radius: parent.radius + 4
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
