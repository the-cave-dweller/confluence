// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
import QtQuick
import QtQuick.Templates as Base
import Confluence

// The heading of a pack or a folder: what it is, how many it has, a mark for
// each network, and its menu.
Item {
    id: head
    // As `StickerView.head` tells it.
    property var section: ({})
    // With a button for its menu, which holding it opens too.
    property bool offers: false
    default property alias ends: ends.data
    signal marked(string network)
    signal opened(Item item, var position)

    readonly property bool archived: section.archived ?? false

    TapHandler {
        acceptedButtons: Qt.LeftButton
        enabled: head.section.offers ?? false
        onLongPressed: head.opened(head, point.position)
    }
    OtherTap {
        enabled: head.section.offers ?? false
        onTapped: event => head.opened(head, event.position)
    }

    Item {
        id: sign
        anchors { left: parent.left; leftMargin: 4; verticalCenter: parent.verticalCenter }
        width: 32
        height: 32
        opacity: head.archived ? 0.55 : 1
        readonly property string picture: head.section.picture ?? ""
        Image {
            anchors.centerIn: parent
            width: 24
            height: 24
            source: sign.picture ? App.picture(sign.picture, 0) : ""
            sourceSize: Qt.size(24 * Screen.devicePixelRatio, 24 * Screen.devicePixelRatio)
            fillMode: Image.PreserveAspectFit
        }
        Icon { anchors.centerIn: parent; visible: sign.picture === ""; name: head.section.icon ?? ""; size: 18 }
    }
    Txt {
        id: title
        readonly property real room: tools.x - x - count.width - 14
        // Smaller, and in two lines, before it is cut.
        readonly property bool fits: words.advanceWidth <= room
        objectName: "section-title"
        anchors { left: sign.right; leftMargin: 6; verticalCenter: parent.verticalCenter }
        width: Math.min(Math.ceil(fits ? words.advanceWidth + 1 : room), Math.max(0, room))
        text: head.section.title ?? ""
        font.weight: Font.DemiBold
        font.pixelSize: fits ? Theme.fontSize : Theme.small
        opacity: head.archived ? 0.55 : 1
        wrapMode: Text.WordWrap
        maximumLineCount: fits || head.height < 40 ? 1 : 2
        elide: Text.ElideRight
        Accessible.role: Accessible.Heading
        Accessible.name: text
        TextMetrics { id: words; text: title.text; font.family: title.font.family; font.weight: Font.DemiBold; font.pixelSize: Theme.fontSize }
        HoverHandler { id: pointed }
        Loader {
            active: pointed.hovered && title.truncated
            sourceComponent: Tip { parent: title; text: title.text; visible: true }
        }
    }
    Txt {
        id: count
        anchors { left: title.right; leftMargin: 8; verticalCenter: parent.verticalCenter }
        text: head.section.ready >= 0 && head.section.ready < head.section.count
            ? head.section.ready + " / " + head.section.count : head.section.count > 0 ? head.section.count : ""
        color: Theme.dim
        wrapMode: Text.NoWrap
    }
    Row {
        id: tools
        anchors { right: parent.right; top: parent.top; bottom: parent.bottom }
        Repeater {
            model: head.section.marks ?? []
            NetworkMark {
                required property var modelData
                objectName: "network-mark"
                height: tools.height
                mark: modelData
                onClicked: head.marked(modelData.network)
            }
        }
        IconButton {
            id: more
            objectName: "section-more"
            visible: head.offers && (head.section.offers ?? false)
            height: tools.height
            name: "more"
            text: T.of("Menu")
            onClicked: head.opened(more, null)
        }
        Row { id: ends; height: parent.height }
    }
}
