// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
import QtQuick
import Confluence

// A code to be typed somewhere else, each character in a box of its own.
Row {
    id: boxes
    // In the groups it is read in.
    property var groups: []
    property bool narrow: false

    spacing: 12
    Accessible.role: Accessible.StaticText
    Accessible.name: groups.join("-")
    Repeater {
        model: boxes.groups
        Row {
            id: group
            required property string modelData
            spacing: 4
            Repeater {
                model: group.modelData.split("")
                Rectangle {
                    required property string modelData
                    objectName: "code-box"
                    // Eight of them beside each other on the narrowest phone.
                    width: boxes.narrow ? 36 : 40
                    height: 52
                    radius: 10
                    color: Theme.card
                    border.width: 1
                    border.color: Theme.line
                    Txt { anchors.centerIn: parent; text: parent.modelData; font.pixelSize: Theme.fontSize + 9; font.weight: Font.Bold; wrapMode: Text.NoWrap }
                }
            }
        }
    }
}
