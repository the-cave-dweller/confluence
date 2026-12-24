// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
import QtQuick
import QtQuick.Templates as Base
import Confluence

// The look of the program. Every change shows and is kept at once.
AppDialog {
    id: dialog
    title: T.of("Appearance")
    wide: 520
    tall: 700

    component ColorRow: ActionRow {
        id: line
        property string key
        property color shown
        readonly property var chosen: Theme.look[key]
        tappable: true
        subtitle: chosen === undefined ? about : chosen
        property string about
        onClicked: picker.start(title, String(shown), color => Theme.set(key, color))
        IconButton {
            visible: line.chosen !== undefined
            name: "undo"
            text: T.of("Back to the default")
            onClicked: Theme.set(line.key, undefined)
        }
        Item {
            width: 52
            height: 44
            Rectangle {
                anchors.centerIn: parent
                width: 40
                height: 28
                radius: 8
                color: line.shown
                border.width: 1
                border.color: Qt.alpha(Theme.text, 0.3)
            }
        }
    }

    Scroller {
        Group {
            title: T.of("Theme")
            Item {
                width: parent.width
                height: 60
                Rectangle {
                    id: track
                    anchors { fill: parent; margins: 8 }
                    radius: 10
                    color: Theme.press
                    Row {
                        anchors.fill: parent
                        Repeater {
                            model: [{ id: "system", title: T.of("Follow the system") }, { id: "light", title: T.of("Light") }, { id: "dark", title: T.of("Dark") }]
                            Base.AbstractButton {
                                id: way
                                required property var modelData
                                readonly property bool current: (Theme.look.scheme ?? "system") === modelData.id
                                objectName: "scheme"
                                width: track.width * [0.44, 0.28, 0.28][["system", "light", "dark"].indexOf(modelData.id)]
                                height: track.height
                                Accessible.name: modelData.title
                                Accessible.role: Accessible.RadioButton
                                Accessible.checked: current
                                background: Item {
                                    Rectangle { anchors { fill: parent; margins: 3 } radius: 8; color: way.current ? Theme.accent : way.pressed ? Theme.press : "transparent" }
                                }
                                contentItem: Txt {
                                    text: way.modelData.title
                                    color: way.current ? Theme.onAccent : Theme.text
                                    font.weight: way.current ? Font.DemiBold : Font.Normal
                                    horizontalAlignment: Text.AlignHCenter
                                    verticalAlignment: Text.AlignVCenter
                                    wrapMode: Text.NoWrap
                                    elide: Text.ElideRight
                                }
                                onClicked: Theme.set("scheme", modelData.id)
                            }
                        }
                    }
                }
            }
        }
        Group {
            title: T.of("Ready-made themes")
            Item {
                width: parent.width
                height: presets.height + 16
                Flow {
                    id: presets
                    // Whole columns, in the middle.
                    readonly property int fits: Math.min(7, Math.floor((parent.width - 16) / 68))
                    x: Math.round((parent.width - width) / 2)
                    y: 8
                    width: fits * 68
                    Repeater {
                        model: Theme.presets
                        Base.AbstractButton {
                            id: preset
                            required property var modelData
                            objectName: "preset"
                            width: 68
                            height: 74
                            Accessible.name: modelData.title
                            background: Rectangle { radius: 10; color: preset.pressed ? Theme.press : preset.hovered ? Theme.hover : "transparent" }
                            contentItem: Item {
                                Rectangle {
                                    anchors.horizontalCenter: parent.horizontalCenter
                                    y: 8
                                    width: 36
                                    height: 36
                                    radius: 18
                                    color: preset.modelData.accent || Theme.card
                                    border.width: 1
                                    border.color: Qt.alpha(Theme.text, 0.3)
                                    Icon { visible: !preset.modelData.accent; anchors.centerIn: parent; name: "undo"; size: 18 }
                                }
                                Txt {
                                    anchors { bottom: parent.bottom; bottomMargin: 6; horizontalCenter: parent.horizontalCenter }
                                    text: preset.modelData.title
                                    font.pixelSize: 12
                                    wrapMode: Text.NoWrap
                                }
                            }
                            onClicked: Theme.applyPreset(modelData.name)
                        }
                    }
                }
            }
        }
        Group {
            title: T.of("Colours")
            ColorRow { objectName: "color-accent"; key: "accent"; title: T.of("Accent colour"); about: T.of("The system's"); shown: Theme.accent }
            ColorRow { key: "bubble_mine"; title: T.of("My bubbles"); about: T.of("From the accent colour"); shown: Theme.mine }
            ColorRow { key: "bubble_theirs"; title: T.of("Bubbles I receive"); about: T.of("From the theme"); shown: Theme.theirs }
            ColorRow { key: "background"; title: T.of("Chat background"); about: T.of("From the theme"); shown: Theme.background }
            ActionRow {
                title: T.of("Background picture")
                subtitle: Theme.wallpaper ? App.fileName(Theme.wallpaper) : T.of("None")
                last: true
                IconButton { visible: Theme.wallpaper !== ""; name: "undo"; text: T.of("Back to the default"); onClicked: Theme.set("wallpaper", undefined) }
                TextButton {
                    text: T.of("Choose…")
                    onClicked: Ui.files("open", { filters: [T.of("Pictures") + " (*.png *.jpg *.jpeg *.webp *.bmp *.gif *.svg *.PNG *.JPG *.JPEG)"] },
                        files => Theme.set("wallpaper", App.localPath(files[0])))
                }
            }
        }
        Group {
            title: T.of("Messages")
            ActionRow {
                title: T.of("Text size")
                Stepper { objectName: "text-size"; from: 70; to: 200; step: 5; unit: " %"; value: Math.round(Theme.messageScale * 100); onChosen: v => Theme.set("text_percent", v) }
            }
            ActionRow {
                title: T.of("Bubble corners")
                last: true
                Stepper { from: 0; to: 28; value: Theme.radius; onChosen: v => Theme.set("radius", v) }
            }
        }
    }

    ColorPicker { id: picker }
}
