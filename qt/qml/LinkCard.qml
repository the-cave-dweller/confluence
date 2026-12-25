// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
import QtQuick
import Confluence

// What the link of a message leads to. A tap opens what was written there,
// whatever the page says that its address is. It is no button, which would keep
// the finger that holds, pulls or scrolls the message.
Rectangle {
    id: preview
    required property var holder
    // {link, site, title, description, picture, width, height}
    readonly property var card: holder.message.card ?? ({ link: "", site: "", title: "", description: "", picture: "", width: 0, height: 0 })
    readonly property bool pictured: card.picture !== ""
    // Width of the picture in a bubble with room for it, and its height at most.
    readonly property int wide: 264
    readonly property int tall: 160

    objectName: "link-card"
    width: Math.min(holder.across, Math.max(pictured ? wide : 0, Math.ceil(Math.max(site.implicitWidth, title.implicitWidth, description.implicitWidth))) + 11 + 8, wide + 60)
    height: lines.height + 12
    radius: 5
    color: Qt.alpha(holder.ink, finger.pressed ? 0.16 : mouse.hovered ? 0.1 : 0.07)
    // The keyboard is on it.
    border.width: activeFocus ? 2 : 0
    border.color: holder.accent
    activeFocusOnTab: true
    Accessible.role: Accessible.Link
    Accessible.focusable: true
    Accessible.name: [card.site, card.title, card.description].filter(text => text !== "").join(", ") || card.link
    Accessible.onPressAction: open()
    Keys.onPressed: event => {
        if ([Qt.Key_Return, Qt.Key_Enter, Qt.Key_Space].indexOf(event.key) >= 0)
            open();
        else
            event.accepted = false;
    }
    function open() { App.openAddress(card.link); }
    TapHandler { id: finger; onTapped: preview.open() }
    HoverHandler { id: mouse; cursorShape: Qt.PointingHandCursor }

    Rectangle { width: 3; height: parent.height; radius: 1.5; color: preview.holder.accent }
    Column {
        id: lines
        x: 11
        y: 6
        width: parent.width - x - 8
        spacing: 2
        Txt { id: site; objectName: "link-site"; visible: text !== ""; width: parent.width; text: preview.card.site; color: preview.holder.accent; font.pixelSize: preview.holder.smallPx; wrapMode: Text.NoWrap; elide: Text.ElideRight }
        Txt { id: title; objectName: "link-title"; visible: text !== ""; width: parent.width; text: preview.card.title; color: preview.holder.ink; font.pixelSize: preview.holder.px; font.weight: Font.DemiBold; maximumLineCount: 2; elide: Text.ElideRight }
        Txt { id: description; visible: text !== ""; width: parent.width; text: preview.card.description; color: preview.holder.ink; font.pixelSize: preview.holder.smallPx; maximumLineCount: 3; elide: Text.ElideRight }
        Item {
            visible: preview.pictured
            width: parent.width
            height: picture.height + 4
            Image {
                id: picture
                objectName: "link-picture"
                y: 4
                width: parent.width
                height: Math.max(1, Math.min(preview.tall, Math.round(width * preview.card.height / Math.max(1, preview.card.width))))
                source: preview.pictured ? App.cover(preview.card.picture, Math.round(6 * Screen.devicePixelRatio)) : ""
                sourceSize: Qt.size(Math.ceil(width * Screen.devicePixelRatio), Math.ceil(height * Screen.devicePixelRatio))
            }
        }
    }
}
