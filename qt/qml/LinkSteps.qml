// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
import QtQuick
import Confluence

// The steps of a way to link an account, with their numbers. `at` is the one
// the user is at; without it none of them stands out.
Column {
    id: list
    property var steps: []
    property int at: -1

    width: parent ? parent.width : 0
    spacing: 10
    Accessible.role: Accessible.List
    Repeater {
        model: list.steps
        Item {
            id: step
            required property int index
            required property string modelData
            readonly property bool done: index < list.at
            readonly property bool later: list.at >= 0 && index > list.at
            objectName: done ? "step-done" : later ? "step-later" : "step"
            width: list.width
            height: Math.max(circle.height, words.height)
            Accessible.role: Accessible.ListItem
            Accessible.name: modelData
            Rectangle {
                id: circle
                anchors.verticalCenter: parent.verticalCenter
                width: 28
                height: 28
                radius: 14
                color: step.done ? Qt.alpha(Theme.accent, 0.15) : step.later ? Qt.alpha(Theme.text, 0.1) : Theme.accent
                Icon { anchors.centerIn: parent; visible: step.done; name: "check"; size: 16; color: Theme.accentText }
                Txt { anchors.centerIn: parent; visible: !step.done; text: step.index + 1; color: step.later ? Theme.text : Theme.onAccent; font.weight: Font.Bold; wrapMode: Text.NoWrap }
            }
            Txt {
                id: words
                anchors { left: circle.right; leftMargin: 12; right: parent.right; verticalCenter: parent.verticalCenter }
                text: step.modelData
                opacity: step.done || step.later ? 0.6 : 1
            }
        }
    }
}
