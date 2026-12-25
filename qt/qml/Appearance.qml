// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
import QtQuick
import QtQuick.Templates as Base
import Confluence

// The look of the program. Every change shows and is kept at once.
Item {
    id: page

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
                height: scheme.height + 16
                Choices {
                    id: scheme
                    x: 8
                    y: 8
                    width: parent.width - 16
                    name: "scheme"
                    ways: [{ id: "system", title: T.of("Follow the system") }, { id: "light", title: T.of("Light") }, { id: "dark", title: T.of("Dark") }]
                    current: Theme.look.scheme ?? "system"
                    onChosen: id => Theme.set("scheme", id)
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
                    // Whole columns, in the middle: all in one row, or in rows
                    // of four, so that none is left alone.
                    readonly property int room: Math.floor((parent.width - 16) / 68)
                    readonly property int fits: room >= Theme.presets.length ? Theme.presets.length : Math.min(4, room)
                    x: Math.round((parent.width - width) / 2)
                    y: 8
                    width: fits * 68
                    Repeater {
                        model: Theme.presets
                        Base.AbstractButton {
                            id: preset
                            required property var modelData
                            // The accent of one that goes with it is the one in use.
                            readonly property bool own: modelData.name === "Solid"
                            readonly property bool plain: modelData.accent === "" && !own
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
                                    color: preset.own ? Theme.accent : preset.plain ? Theme.card : preset.modelData.accent
                                    border.width: 1
                                    border.color: Qt.alpha(Theme.text, 0.3)
                                    Icon { visible: preset.plain; anchors.centerIn: parent; name: "undo"; size: 18 }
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
                IconButton { visible: Theme.wallpaper !== ""; name: "undo"; text: T.of("Back to the default"); onClicked: Theme.set("wallpaper", undefined) }
                TextButton {
                    text: T.of("Choose…")
                    onClicked: Ui.files("open", { filters: [T.of("Pictures") + " (*.png *.jpg *.jpeg *.webp *.bmp *.gif *.svg *.PNG *.JPG *.JPEG)"] },
                        files => Theme.set("wallpaper", App.localPath(files[0])))
                }
            }
            ChoiceRow {
                objectName: "pattern-row"
                title: T.of("Pattern")
                // The picture is over it.
                greyed: Theme.wallpaper !== ""
                subtitle: greyed ? T.of("Not used with a background picture") : ""
                last: true
                name: "pattern"
                ways: [{ id: "none", title: T.of("No pattern") }, { id: "dots", title: T.of("Dots") }, { id: "doodles", title: T.of("Doodles") }]
                current: Theme.pattern
                onChosen: id => Theme.set("pattern", id)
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
                Stepper { from: 0; to: 28; value: Theme.radius; onChosen: v => Theme.set("radius", v) }
            }
            ChoiceRow {
                title: T.of("Bubble tails")
                name: "tails"
                ways: [{ id: "corner", title: T.of("Corner") }, { id: "drawn", title: T.of("Drawn") }]
                current: Theme.drawnTails ? "drawn" : "corner"
                onChosen: id => Theme.set("tails", id)
            }
            ActionRow {
                objectName: "time-always"
                title: T.of("Time on each message")
                last: true
                tappable: true
                Accessible.role: Accessible.CheckBox
                Accessible.checked: Theme.timeAlways
                onClicked: Theme.set("time_always", !Theme.timeAlways)
                Toggle {
                    on: Theme.timeAlways
                    focusPolicy: Qt.NoFocus
                    Accessible.ignored: true
                    onClicked: Theme.set("time_always", !Theme.timeAlways)
                }
            }
        }
        Group {
            title: T.of("Chat list")
            ChoiceRow {
                title: T.of("Network mark")
                name: "network-mark"
                ways: [{ id: "badge", title: T.of("Badge") }, { id: "edge", title: T.of("Coloured edge") }]
                current: Theme.networkEdge ? "edge" : "badge"
                onChosen: id => Theme.set("network_mark", id)
            }
            ActionRow {
                objectName: "compact"
                title: T.of("Compact list")
                last: true
                tappable: true
                Accessible.role: Accessible.CheckBox
                Accessible.checked: Theme.compact
                onClicked: Theme.set("compact", !Theme.compact)
                Toggle {
                    on: Theme.compact
                    focusPolicy: Qt.NoFocus
                    Accessible.ignored: true
                    onClicked: Theme.set("compact", !Theme.compact)
                }
            }
        }
        Group {
            title: T.of("Motion")
            ChoiceRow {
                title: T.of("Animations")
                subtitle: Motion.choice === "system" && !Motion.on ? T.of("The system has them off") : ""
                name: "motion"
                ways: [{ id: "system", title: T.of("Follow the system") }, { id: "on", title: T.of("Always on") }, { id: "off", title: T.of("Off") }]
                current: Motion.choice
                onChosen: id => Theme.set("motion", id)
            }
            ChoiceRow {
                title: T.of("Animated stickers")
                last: true
                name: "media-motion"
                ways: [{ id: "always", title: T.of("Always play") }, { id: "tap", title: T.of("Play on tap") }, { id: "never", title: T.of("Never play") }]
                current: Motion.media
                onChosen: id => Theme.set("media_motion", id)
            }
        }
    }

    ColorPicker { id: picker }
}
