// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
import QtQuick
import QtQuick.Templates as Base
import Confluence

// Those who are chosen among some people. A tap takes one off.
Flickable {
    id: chosen
    // Those to choose from.
    required property var people
    readonly property bool some: people.chosen.length > 0
    // Where a finger is not what takes them off.
    property bool small: false

    height: Math.min(chips.height, 120)
    contentHeight: chips.height
    clip: true
    boundsBehavior: Flickable.StopAtBounds
    // The one that was just added is in sight.
    onContentHeightChanged: contentY = Math.max(0, contentHeight - height)
    Base.ScrollBar.vertical: Bar {}
    Flow {
        id: chips
        width: parent.width
        spacing: 6
        Repeater {
            model: chosen.people.chosen
            Base.AbstractButton {
                id: chip
                required property var modelData
                objectName: "person-chip"
                width: Math.min(chips.width, Math.ceil(who.implicitWidth) + 44)
                height: chosen.small ? 32 : 44
                text: modelData.name
                Accessible.name: T.of("Remove") + " " + text
                onClicked: chosen.people.turn(modelData.contact)
                background: Rectangle {
                    radius: height / 2
                    color: chip.pressed || chip.hovered ? Qt.alpha(Theme.text, 0.16) : Theme.press
                    border.width: chip.visualFocus ? 2 : 0
                    border.color: Theme.accentText
                }
                contentItem: Item {
                    Txt {
                        id: who
                        anchors { left: parent.left; leftMargin: 14; right: cross.left; rightMargin: 6; verticalCenter: parent.verticalCenter }
                        text: chip.text
                        wrapMode: Text.NoWrap
                        elide: Text.ElideRight
                    }
                    Icon { id: cross; anchors { right: parent.right; rightMargin: 10; verticalCenter: parent.verticalCenter } name: "close"; size: 14; color: Theme.dim }
                }
            }
        }
    }
}
