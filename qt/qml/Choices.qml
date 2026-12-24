// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
import QtQuick
import QtQuick.Templates as Base
import Confluence

// A few ways, one of them in force, side by side. Each is as wide as its words
// need; words that do not fit in one line go on in a second.
Rectangle {
    id: choices
    // [{id, title}]
    property var ways: []
    property string current
    // The name tests find the ways by.
    property string name
    signal chosen(string id)

    height: tall.height + 12
    radius: 10
    color: Theme.press
    readonly property real wanted: {
        let sum = 0;
        for (let i = 0; i < rows.count; ++i)
            sum += rows.itemAt(i)?.wanted ?? 0;
        return sum;
    }
    // As tall as the tallest way.
    Item {
        id: tall
        height: {
            let most = 32;
            for (let i = 0; i < rows.count; ++i)
                most = Math.max(most, rows.itemAt(i)?.contentItem.implicitHeight ?? 0);
            return most;
        }
    }
    Row {
        anchors.fill: parent
        Repeater {
            id: rows
            model: choices.ways
            Base.AbstractButton {
                id: way
                required property var modelData
                readonly property bool current: choices.current === modelData.id
                // Measured in bold, so nothing moves when another is chosen.
                readonly property real wanted: words.advanceWidth + 20
                objectName: choices.name
                width: choices.wanted > 0 ? choices.width * wanted / choices.wanted : 0
                height: choices.height
                Accessible.name: modelData.title
                Accessible.role: Accessible.RadioButton
                Accessible.checked: current
                TextMetrics { id: words; text: way.modelData.title; font.family: label.font.family; font.pixelSize: Theme.fontSize; font.weight: Font.DemiBold }
                background: Item {
                    Rectangle {
                        anchors { fill: parent; margins: 3 }
                        radius: 8
                        color: way.current ? Theme.accent : way.pressed ? Theme.press : "transparent"
                        border.width: way.visualFocus ? 2 : 0
                        border.color: Theme.accentText
                    }
                }
                contentItem: Txt {
                    id: label
                    leftPadding: 6
                    rightPadding: 6
                    text: way.modelData.title
                    color: way.current ? Theme.onAccent : Theme.text
                    font.weight: way.current ? Font.DemiBold : Font.Normal
                    horizontalAlignment: Text.AlignHCenter
                    verticalAlignment: Text.AlignVCenter
                    wrapMode: Text.WordWrap
                    maximumLineCount: 2
                    elide: Text.ElideRight
                }
                onClicked: choices.chosen(modelData.id)
            }
        }
    }
}
