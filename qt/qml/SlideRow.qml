// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
import QtQuick
import QtQuick.Templates as Base
import Confluence

// A line of a group with a number to choose along a line. One that is `greyed`
// waits for another, and its `subtitle` says what for.
Item {
    id: row
    property string title
    property string subtitle
    property int from: 0
    property int to: 100
    property int step: 1
    property int value: 0
    property string unit
    // Where it is by itself, if that is marked.
    property var mark
    property bool greyed: false
    // The others draw the line under them.
    property bool last: parent?.tail === row
    signal chosen(int value)

    width: parent ? parent.width : 0
    height: column.height + 16
    enabled: !greyed
    Column {
        id: column
        anchors { left: parent.left; right: parent.right; leftMargin: 14; rightMargin: 14 }
        y: 10
        Txt { width: parent.width; text: row.title; color: row.greyed ? Theme.dim : Theme.text }
        Txt { objectName: "slide-subtitle"; width: parent.width; topPadding: 2; text: row.subtitle; visible: text !== ""; color: Theme.dim; font.pixelSize: Theme.small }
        Item {
            width: parent.width
            height: slider.height + (below.visible ? below.height - 10 : 0)
            opacity: row.greyed ? 0.4 : 1
            // The wheel goes on with the page, instead of changing what lies there.
            Base.Slider {
                id: slider
                objectName: "slider"
                anchors { left: parent.left; right: says.left; rightMargin: 8 }
                height: 44
                from: row.from
                to: row.to
                stepSize: row.step
                snapMode: Base.Slider.SnapAlways
                value: row.value
                Accessible.name: row.title
                onMoved: {
                    const at = Math.round(value);
                    if (at !== row.value)
                        row.chosen(at);
                }
                background: Item {
                    Rectangle {
                        x: slider.handle.width / 2
                        anchors.verticalCenter: parent.verticalCenter
                        width: parent.width - slider.handle.width
                        height: 4
                        radius: 2
                        color: Qt.alpha(Theme.text, 0.18)
                        Rectangle { width: parent.width * slider.visualPosition; height: parent.height; radius: 2; color: Theme.accent }
                    }
                    Rectangle {
                        visible: below.visible
                        x: Math.round(below.at - width / 2)
                        y: 30
                        width: 2
                        height: 5
                        radius: 1
                        color: Theme.dim
                    }
                }
                handle: Rectangle {
                    x: slider.visualPosition * (slider.width - width)
                    anchors.verticalCenter: parent.verticalCenter
                    width: 20
                    height: 20
                    radius: 10
                    color: Theme.accent
                    border.width: slider.visualFocus ? 3 : 0
                    border.color: Theme.text
                }
            }
            Txt {
                id: below
                readonly property real at: slider.handle.width / 2 + (slider.width - slider.handle.width) * ((row.mark ?? 0) - row.from) / (row.to - row.from)
                visible: row.mark !== undefined
                x: Math.round(at - width / 2)
                y: slider.height - 10
                text: visible ? row.mark + row.unit : ""
                color: Theme.dim
                font.pixelSize: Theme.small
                wrapMode: Text.NoWrap
            }
            Txt {
                id: says
                objectName: "slide-value"
                anchors.right: parent.right
                height: slider.height
                width: Math.max(28, Math.ceil(widest.advanceWidth) + 2)
                text: Math.round(slider.value) + row.unit
                font.features: ({ tnum: 1 })
                horizontalAlignment: Text.AlignRight
                verticalAlignment: Text.AlignVCenter
                wrapMode: Text.NoWrap
                TextMetrics { id: widest; text: row.to + row.unit; font: says.font }
            }
        }
    }
    Rectangle {
        visible: !row.last
        anchors { left: parent.left; right: parent.right; bottom: parent.bottom; leftMargin: 12; rightMargin: 12 }
        height: 1
        color: Theme.line
    }
}
