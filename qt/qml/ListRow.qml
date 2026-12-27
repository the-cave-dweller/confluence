// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
import QtQuick
import QtQuick.Templates as Base
import Confluence

// A row of the list of chats: a face with its network, a name with the time
// and what else is known of it, and a second line that whoever uses it fills.
Base.AbstractButton {
    id: row
    // {avatar, line, height}, from the page: every row is as high as the
    // others, whatever is written in it.
    required property var measure
    property string name
    property string avatar
    property string networkIcon
    property string networkColor
    property bool muted: false
    // It is found in a search and lies in the archive.
    property bool tagged: false
    property string status
    property string time
    // There is something to read in it.
    property bool lit: false
    // The account it comes through.
    property string via
    // It is the one that is open, or the one a menu is about.
    property bool current: false
    property bool picked: false
    default property alias line: line.data
    // Where every chat is of one network there is nothing to tell apart.
    readonly property bool marked: Chats.marked && networkIcon !== ""
    readonly property color ground: current ? Qt.alpha(Theme.accent, 0.24) : pressed || picked ? Theme.press : hovered || visualFocus ? Theme.hover : "transparent"

    height: measure.height
    Accessible.name: name
    background: Item {
        Rectangle {
            anchors { fill: parent; leftMargin: 6; rightMargin: 6; topMargin: 1; bottomMargin: 1 }
            radius: 12
            color: row.ground
        }
    }
    contentItem: Item {
        Avatar {
            id: face
            x: 16
            anchors.verticalCenter: parent.verticalCenter
            size: row.measure.avatar
            name: row.name
            path: row.avatar
        }
        // Its network, on a corner of the picture. The ring is what lies
        // behind the row.
        Rectangle {
            objectName: "network-badge"
            visible: row.marked && !Theme.networkEdge
            anchors { right: face.right; bottom: face.bottom; margins: -2 }
            // A small picture is not to be covered by it.
            width: face.size < 40 ? 18 : 22
            height: width
            radius: width / 2
            color: Qt.tint(Theme.window, row.ground)
            Rectangle {
                anchors { fill: parent; margins: 2 }
                radius: width / 2
                color: row.networkColor
                Icon { anchors.centerIn: parent; name: row.networkIcon; size: face.size < 40 ? 9 : 11; color: "#ffffff" }
            }
        }
        // Or at the side of the row.
        Rectangle {
            objectName: "network-edge"
            visible: row.marked && Theme.networkEdge
            anchors { top: parent.top; bottom: parent.bottom; topMargin: 7; bottomMargin: 7 }
            x: 7
            width: 3
            radius: 1.5
            color: row.networkColor
        }
        Item {
            id: top
            anchors { left: face.right; leftMargin: 14; right: parent.right; rightMargin: 18; bottom: parent.verticalCenter }
            height: row.measure.line
            Txt {
                id: title
                height: parent.height
                width: Math.min(Math.ceil(implicitWidth), parent.width - marks.width - ends.width - 8)
                verticalAlignment: Text.AlignVCenter
                text: row.name
                font.weight: Font.DemiBold
                wrapMode: Text.NoWrap
                elide: Text.ElideRight
            }
            Row {
                id: marks
                anchors { left: title.right; verticalCenter: parent.verticalCenter }
                leftPadding: 5
                spacing: 5
                Icon {
                    objectName: "chat-muted"
                    visible: row.muted
                    anchors.verticalCenter: parent.verticalCenter
                    name: "bell-off"
                    size: 14
                    color: Theme.dim
                }
                Rectangle {
                    objectName: "chat-tag"
                    visible: row.tagged
                    anchors.verticalCenter: parent.verticalCenter
                    width: tag.implicitWidth + 14
                    height: tag.implicitHeight + 2
                    radius: height / 2
                    color: Qt.alpha(Theme.text, 0.1)
                    Txt {
                        id: tag
                        anchors.centerIn: parent
                        text: T.of("In the archive")
                        font.pixelSize: Math.round(Theme.fontSize * 0.75)
                        wrapMode: Text.NoWrap
                    }
                }
            }
            Row {
                id: ends
                anchors { right: parent.right; verticalCenter: parent.verticalCenter }
                spacing: 5
                Delivery {
                    objectName: "chat-status"
                    anchors.verticalCenter: parent.verticalCenter
                    status: row.status
                }
                Txt {
                    objectName: "chat-time"
                    text: row.time
                    color: row.lit ? Theme.accentText : Theme.dim
                    font.pixelSize: Theme.small
                    wrapMode: Text.NoWrap
                }
                Txt {
                    objectName: "chat-via"
                    visible: text !== ""
                    width: visible ? Math.min(implicitWidth, 110) : 0
                    text: row.via
                    color: Theme.dim
                    font.pixelSize: Theme.small
                    wrapMode: Text.NoWrap
                    elide: Text.ElideRight
                }
            }
        }
        Item {
            id: line
            anchors { left: top.left; right: top.right; top: top.bottom; topMargin: 1 }
            height: row.measure.line
        }
    }
}
