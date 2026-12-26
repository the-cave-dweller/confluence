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

    // It stays while what is chosen for it scrolls.
    LookPreview {
        id: preview
        objectName: "look-preview"
        x: Math.round((parent.width - width) / 2)
        y: 12
        width: Math.min(parent.width - 24, 560)
    }
    Item {
        anchors { fill: parent; topMargin: preview.y + preview.height }
        Scroller {
            Group {
                title: T.of("Theme")
                ActionRow {
                    title: T.of("Light or dark")
                    Choices {
                        width: 3 * 48
                        name: "scheme"
                        ways: [{ id: "system", title: T.of("Follow the system"), icon: "screen" }, { id: "light", title: T.of("Light"), icon: "sun" }, { id: "dark", title: T.of("Dark"), icon: "moon" }]
                        current: Theme.look.scheme ?? "system"
                        onChosen: id => Theme.set("scheme", id)
                    }
                }
            }
            Group {
                title: T.of("Ready-made themes")
                Flickable {
                    id: themes
                    // They are other ones in the dark, and stay where they are.
                    readonly property var all: Theme.presets
                    objectName: "presets"
                    width: parent.width
                    height: minis.height + 16
                    contentWidth: minis.width + 16
                    boundsBehavior: Flickable.StopAtBounds
                    clip: true
                    Base.ScrollBar.horizontal: Bar {}
                    Row {
                        id: minis
                        x: 8
                        y: 6
                        Repeater {
                            model: themes.all.length
                            MiniChat {
                                required property int index
                                objectName: "preset"
                                theme: themes.all[index]
                                worn: Theme.worn === theme.name
                                onClicked: Theme.applyPreset(theme.name)
                            }
                        }
                    }
                    // The one that is worn is in sight at first.
                    Component.onCompleted: {
                        const at = all.findIndex(theme => theme.name === Theme.worn);
                        contentX = Math.max(0, Math.min((at + 0.5) * 88 + 8 - width / 2, contentWidth - width));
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
                SlideRow {
                    objectName: "wallpaper-dim"
                    title: T.of("Dim the picture")
                    greyed: Theme.wallpaper === ""
                    subtitle: greyed ? T.of("Needs a background picture") : ""
                    to: 60
                    step: 5
                    unit: " %"
                    value: Theme.wallpaperDim
                    onChosen: v => Theme.set("dim", v)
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
                SlideRow {
                    objectName: "text-size"
                    title: T.of("Text size")
                    from: 70
                    to: 200
                    step: 5
                    unit: " %"
                    mark: 100
                    value: Math.round(Theme.messageScale * 100)
                    onChosen: v => Theme.set("text_percent", v)
                }
                SlideRow {
                    objectName: "corners"
                    title: T.of("Bubble corners")
                    to: 28
                    mark: 16
                    value: Theme.radius
                    onChosen: v => Theme.set("radius", v)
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
            Group {
                ActionRow {
                    objectName: "restore"
                    name: "undo"
                    title: T.of("Restore everything")
                    tappable: true
                    onClicked: Ui.ask(T.of("Restore the look to its defaults?"), "", T.of("Restore everything"), true, () => Theme.restore())
                }
            }
        }
    }

    ColorPicker { id: picker }
}
