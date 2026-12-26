// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
import QtQuick
import QtQuick.Templates as Base
import Confluence

// What was found in the conversation on screen, in the place of its messages.
Item {
    id: results
    property int most: 860
    signal wanted(string message)

    function fill() {
        if (list.contentHeight - (list.contentY - list.originY) - list.height < 300)
            Found.more();
    }
    Rectangle { anchors.fill: parent; color: Theme.window }
    // Nothing goes through to the messages.
    MouseArea { anchors.fill: parent }
    Connections { target: Found; function onPaged() { Qt.callLater(results.fill); } }

    ListView {
        id: list
        objectName: "found"
        anchors.fill: parent
        clip: true
        topMargin: 6
        bottomMargin: 6
        boundsBehavior: Flickable.StopAtBounds
        model: Found
        Base.ScrollBar.vertical: Bar {}
        onContentYChanged: results.fill()
        footer: Item { width: 1; height: waits.visible ? 48 : 0 }
        delegate: Base.AbstractButton {
            id: row
            required property string message
            required property string who
            required property string when
            required property string excerpt
            objectName: "found-row"
            // What it shows is in the middle of it.
            readonly property int across: Math.min(width - 12, results.most)
            width: list.width
            height: words.height + 20
            Accessible.name: who + ", " + when
            background: Item {
                Rectangle {
                    anchors.centerIn: parent
                    width: row.across
                    height: parent.height
                    radius: 12
                    color: row.pressed ? Theme.press : row.hovered || row.visualFocus ? Theme.hover : "transparent"
                }
            }
            contentItem: Item {
                Column {
                    id: words
                    x: Math.round((row.width - width) / 2)
                    y: 10
                    width: row.across - 24
                    spacing: 3
                    Item {
                        width: parent.width
                        height: Math.max(name.height, stamp.height)
                        Txt { id: name; width: parent.width - stamp.width - 10; text: row.who; font.weight: Font.DemiBold; wrapMode: Text.NoWrap; elide: Text.ElideRight }
                        Txt { id: stamp; anchors { right: parent.right; baseline: name.baseline } text: row.when; color: Theme.dim; font.pixelSize: Theme.small; wrapMode: Text.NoWrap }
                    }
                    Txt {
                        width: parent.width
                        // The only markup is that of the match: the rest was
                        // escaped with it.
                        textFormat: Text.StyledText
                        text: row.excerpt
                        color: Theme.dim
                        maximumLineCount: 2
                        elide: Text.ElideRight
                    }
                }
            }
            onClicked: results.wanted(message)
        }
    }
    Spinner {
        id: waits
        visible: Found.loading
        anchors.horizontalCenter: parent.horizontalCenter
        y: list.count === 0 ? 40 : parent.height - height - 10
    }
    EmptyPage {
        objectName: "found-nothing"
        anchors.fill: parent
        visible: Found.nothing
        icon: "search"
        title: T.fill("Nothing found for “{}”", Found.query.trim())
    }
}
