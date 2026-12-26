// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
import QtQuick
import QtQuick.Templates as Base
import Confluence

// A few ways, one of them in force, side by side. Each is as wide as its words
// need; words that do not fit in one line go on in a second, and none is cut
// while there is room for the longest one of each. One can have an icon instead.
Rectangle {
    id: choices
    // [{id, title, icon}]
    property var ways: []
    property string current
    // The name tests find the ways by.
    property string name
    signal chosen(string id)

    height: tall.height + 12
    radius: 10
    color: Theme.press
    function sum(part) {
        let all = 0;
        for (let i = 0; i < rows.count; ++i)
            all += rows.itemAt(i)?.[part] ?? 0;
        return all;
    }
    readonly property real wanted: sum("wanted")
    readonly property real least: sum("least")
    readonly property bool tight: wanted > width && least < width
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
                readonly property string sign: modelData.icon ?? ""
                readonly property real wanted: sign !== "" ? 48 : words.advanceWidth + 20
                readonly property real least: Math.min(wanted, longest.advanceWidth + 20)
                objectName: choices.name
                width: choices.tight ? least + (choices.width - choices.least) * (wanted - least) / (choices.wanted - choices.least)
                    : choices.wanted > 0 ? choices.width * wanted / choices.wanted : 0
                height: choices.height
                Accessible.name: modelData.title
                Accessible.role: Accessible.RadioButton
                Accessible.checked: current
                TextMetrics { id: words; text: way.modelData.title; font.family: label.font.family; font.pixelSize: Theme.fontSize; font.weight: Font.DemiBold }
                TextMetrics {
                    id: longest
                    text: way.modelData.title.split(" ").reduce((most, word) => word.length > most.length ? word : most, "")
                    font: words.font
                }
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
                    text: way.sign === "" ? way.modelData.title : ""
                    color: way.current ? Theme.onAccent : Theme.text
                    font.weight: way.current ? Font.DemiBold : Font.Normal
                    horizontalAlignment: Text.AlignHCenter
                    verticalAlignment: Text.AlignVCenter
                    wrapMode: Text.WordWrap
                    maximumLineCount: 2
                    elide: Text.ElideRight
                    Icon {
                        anchors.centerIn: parent
                        visible: way.sign !== ""
                        name: way.sign
                        size: 20
                        color: way.current ? Theme.onAccent : Theme.text
                    }
                }
                onClicked: choices.chosen(modelData.id)
                Loader {
                    active: way.hovered && way.sign !== ""
                    sourceComponent: Tip { parent: way; text: way.modelData.title; visible: true }
                }
            }
        }
    }
}
