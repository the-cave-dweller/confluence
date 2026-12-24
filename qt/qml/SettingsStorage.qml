// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
import QtQuick
import Confluence

Scroller {
    id: page
    readonly property string stay: T.of("Messages stay. Files are downloaded again when you open them, if the network still has them.")
    // Conversations in the list before all of them are asked for.
    readonly property int first: 8
    property bool every: false
    readonly property var names: every ? Storage.conversations : Storage.conversations.slice(0, first)
    Component.onCompleted: {
        Storage.ask();
        follow();
    }
    onNamesChanged: follow()

    // The conversations in the list. Each keeps its row for as long as it is
    // among them, open or closed, while others leave or go past it.
    ListModel { id: listed }
    function follow() {
        const there = new Set(names);
        for (let i = listed.count - 1; i >= 0; --i)
            if (!there.has(listed.get(i).key))
                listed.remove(i);
        names.forEach((name, i) => {
            let from = i;
            while (from < listed.count && listed.get(from).key !== name)
                ++from;
            if (from === listed.count)
                listed.insert(i, { key: name });
            else if (from !== i)
                listed.move(from, i, 1);
        });
    }

    component Size: Txt {
        color: Theme.dim
        anchors.verticalCenter: parent?.verticalCenter
        rightPadding: 6
        wrapMode: Text.NoWrap
    }

    Group {
        title: T.of("On this device")
        Item {
            width: parent.width
            height: visible ? 64 : 0
            visible: !Storage.known
            Spinner { anchors.centerIn: parent; size: 28 }
        }
        // A part for each kind that can be cleared.
        Item {
            id: bar
            objectName: "storage-bar"
            readonly property var parts: Storage.items.filter(item => item.clearable)
            readonly property var widths: parts.length > 0 ? Storage.widths(strip.width) : []
            visible: parts.length > 0
            width: parent.width
            height: visible ? 36 : 0
            Row {
                id: strip
                anchors { left: parent.left; right: parent.right; leftMargin: 14; rightMargin: 14; verticalCenter: parent.verticalCenter }
                Repeater {
                    model: bar.parts
                    Item {
                        id: part
                        required property var modelData
                        required property int index
                        readonly property bool last: index === bar.parts.length - 1
                        width: bar.widths[index] ?? 0
                        height: 12
                        Rectangle {
                            width: Math.max(1, parent.width - (part.last ? 0 : 2))
                            height: parent.height
                            color: part.modelData.color
                            // The ends are round.
                            topLeftRadius: part.index === 0 ? 6 : 0
                            bottomLeftRadius: topLeftRadius
                            topRightRadius: part.last ? 6 : 0
                            bottomRightRadius: topRightRadius
                        }
                    }
                }
            }
        }
        Repeater {
            model: Storage.items
            ActionRow {
                required property var modelData
                title: modelData.title
                subtitle: modelData.clearable ? modelData.files : ""
                ink: modelData.clearable ? Theme.text : Theme.dim
                lead: modelData.clearable ? dot : null
                Size { text: modelData.size }
                Component {
                    id: dot
                    Rectangle { width: 12; height: 12; radius: 6; color: modelData.color }
                }
            }
        }
        ActionRow {
            visible: Storage.free !== ""
            title: T.of("Free space")
            ink: Theme.dim
            Size { text: Storage.free }
        }
        ActionRow {
            id: clearing
            objectName: "clear"
            readonly property var line: Preferences.rows.clear
            visible: Storage.known && line !== undefined
            tappable: true
            name: "broom"
            title: T.of("Clear downloaded files…")
            subtitle: line?.note ?? ""
            greyed: line?.greyed ?? false
            onClicked: Ui.askWith(clearChoice, T.of("Clear downloaded files?"), page.stay, T.of("Clear"), true, what => Storage.clear(what.kinds, what.days))
        }
    }

    // Which files to clear.
    Component {
        id: clearChoice
        Column {
            id: choice
            property var kinds: Storage.items.filter(item => item.clearable).map(item => item.id)
            property int days: 0
            readonly property bool ready: kinds.length > 0
            readonly property var answer: ({ kinds: kinds, days: days })
            spacing: 12
            // It is not said what the others are.
            Component.onCompleted: kinds = kinds.filter(kind => kind !== "other")
            Group {
                Repeater {
                    // As it was when it was asked.
                    model: Storage.items.filter(item => item.clearable)
                    ActionRow {
                        id: row
                        required property var modelData
                        readonly property bool on: choice.kinds.includes(modelData.id)
                        objectName: "clear-" + modelData.id
                        tappable: true
                        title: modelData.title
                        lead: Component { Tick { on: row.on } }
                        Accessible.role: Accessible.CheckBox
                        Accessible.checked: on
                        onClicked: choice.kinds = on ? choice.kinds.filter(kind => kind !== modelData.id) : choice.kinds.concat([modelData.id])
                        Size { text: row.modelData.size }
                    }
                }
            }
            Group {
                ValueRow {
                    objectName: "clear-age"
                    title: T.of("Which")
                    ways: [{ value: 0, title: T.of("All of them") }, { value: 7, title: T.of("Older than a week") }, { value: 30, title: T.of("Older than a month") }]
                    value: choice.days
                    onChosen: value => choice.days = value
                }
            }
        }
    }

    Group {
        title: T.of("Delete automatically")
        about: T.of("Files leave this device after the time you choose. Messages stay, and a file is downloaded again when you open it. WhatsApp keeps files for a limited time: an old one may not come back.")
        PickRow { setting: "storage.images_days"; title: T.of("Pictures") }
        PickRow { setting: "storage.videos_days"; title: T.of("Videos") }
        PickRow { setting: "storage.voice_days"; title: T.of("Voice messages and audio") }
        PickRow { setting: "storage.files_days"; title: T.of("Files") }
        SwitchRow { setting: "storage.include_sent"; title: T.of("Also files I sent") }
        PickRow { setting: "storage.max_mb"; title: T.of("Keep at most") }
    }

    Group {
        visible: Preferences.rows.conversations !== undefined
        title: T.of("By conversation")
        Repeater {
            model: listed
            ExpandRow {
                id: conversation
                required property string key
                readonly property var about: Storage.about[key] ?? {}
                name: "conversation"
                title: about.name ?? ""
                subtitle: about.files ?? ""
                lead: Component { Avatar { size: 36; name: conversation.title; path: conversation.about.avatar ?? "" } }
                ends: Component { Size { text: conversation.about.size ?? "" } }
                ActionRow {
                    id: kept
                    objectName: "conversation-keep"
                    title: T.of("Keep the media of this conversation")
                    tappable: true
                    Accessible.role: Accessible.CheckBox
                    Accessible.checked: keeps.on
                    onClicked: Storage.keep(conversation.about.account, conversation.about.chat, !keeps.on)
                    Toggle { id: keeps; on: conversation.about.keep ?? false; focusPolicy: Qt.NoFocus; Accessible.ignored: true; onClicked: kept.clicked() }
                }
                ActionRow {
                    objectName: "conversation-empty"
                    visible: conversation.about.removable ?? false
                    tappable: true
                    enabled: !conversation.about.busy
                    ink: Theme.error
                    title: T.of("Delete the files of this conversation")
                    onClicked: {
                        const about = conversation.about;
                        Ui.ask(T.of("Delete the files of this conversation?"), page.stay, T.of("Delete"), true, () => Storage.empty(about.account, about.chat));
                    }
                    Spinner { visible: conversation.about.busy ?? false; size: 20 }
                }
            }
        }
        ActionRow {
            objectName: "conversations-all"
            visible: !page.every && Storage.conversations.length > page.first
            tappable: true
            title: T.of("Show all conversations")
            onClicked: page.every = true
            Item {
                width: 28
                height: 44
                Icon { anchors.centerIn: parent; name: "down"; size: 18; color: Theme.dim }
            }
        }
    }
}
