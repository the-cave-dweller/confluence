// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
import QtQuick
import QtQuick.Templates as Base
import Confluence

// A file in a conversation: what it is, its name and its size, or how its
// download goes, and the time where nothing is written under it.
Base.AbstractButton {
    id: row
    required property var message
    required property var holder
    property int most: Math.min(holder.room, 320)
    readonly property int beside: 44 + 12
    // The message whose time stands in it, if any: its own, or its album.
    property var stamped: null
    // Whether that says anything.
    readonly property bool ended: stamped !== null && stamp.says
    readonly property real wanted: Math.min(most, beside + Math.ceil(Math.max(Math.min(name.implicitWidth, most - beside), line.implicitWidth + (ended ? 8 + stamp.width : 0))))

    objectName: "file-button"
    // From side to side of its bubble, which is as wide as this asks for at
    // least.
    width: holder.span > 0 ? holder.span : wanted
    height: Math.max(48, words.height)
    padding: 0
    Accessible.name: message.file + ", " + (mark.action || message.fileLine)
    // On the page of shared media its message may not be loaded.
    onClicked: (holder.list ?? Chat).touch(message.message)
    onPressAndHold: holder.openMenu(mapToItem(holder, pressX, pressY), message.message)

    background: Rectangle {
        // Around the row, inside its bubble.
        anchors.fill: parent
        anchors.margins: -4
        radius: 12
        color: Qt.alpha(row.holder.ink, row.pressed ? 0.12 : row.hovered ? 0.06 : 0)
        border.width: row.visualFocus ? 2 : 0
        border.color: row.holder.accent
    }
    contentItem: Item {
        Rectangle {
            id: tile
            anchors.verticalCenter: parent.verticalCenter
            width: 44
            height: 44
            radius: 10
            color: Qt.alpha(row.holder.accent, 0.15)
            MediaMark {
                id: mark
                anchors.centerIn: parent
                size: 42
                view: row.message.fileState
                percent: row.message.percent
                stoppable: row.message.stoppable
                up: row.message.goesUp
                still: row.message.fileIcon
                lost: "warning"
                fill: "transparent"
                ink: row.holder.accent
            }
        }
        // The end of a name says what the file is, so it is cut in the
        // middle, which a text of several lines cannot do by itself.
        TextMetrics {
            id: cut
            font: name.font
            text: row.message.file
            elide: Text.ElideMiddle
            elideWidth: (row.most - row.beside) * 1.7
        }
        Column {
            id: words
            x: row.beside
            anchors.verticalCenter: parent.verticalCenter
            width: parent.width - x
            spacing: 2
            Txt {
                id: name
                width: parent.width
                text: cut.elidedText
                color: row.holder.ink
                font.pixelSize: row.holder.px
                font.weight: Font.DemiBold
                maximumLineCount: 2
                elide: Text.ElideRight
            }
            // The time goes under it where there is no room beside it.
            Item {
                // `line.visible` would say no while the page is out of sight,
                // and so keep the line, which is inside, there for good.
                readonly property bool told: line.text !== ""
                readonly property bool apart: row.ended && told && Math.ceil(line.implicitWidth) + 8 + stamp.width > width
                visible: told || row.ended
                width: parent.width
                height: apart ? line.height + stamp.height : Math.max(told ? line.height : 0, row.ended ? stamp.height : 0)
                Txt {
                    id: line
                    objectName: "file-line"
                    visible: text !== ""
                    width: Math.min(Math.ceil(implicitWidth), parent.width)
                    text: row.message.fileLine
                    color: row.holder.dim
                    font.pixelSize: row.holder.smallPx
                    wrapMode: Text.NoWrap
                    elide: Text.ElideRight
                }
                Stamp {
                    id: stamp
                    visible: row.ended
                    anchors { right: parent.right; bottom: parent.bottom }
                    message: row.stamped ?? row.message
                    px: row.holder.smallPx
                    dim: row.holder.dim
                    arrived: row.holder.arrived
                    read: row.holder.wasRead
                    failed: row.holder.failed
                }
            }
        }
    }
}
