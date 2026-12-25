// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
import QtQuick
import Confluence

// What the list of chats shows: a tab for each network, two toggles that go
// along with any of them, and under them the accounts that share the tab.
Item {
    id: tabs
    // At the foot of the list, for the thumb, or else on top of it.
    property bool atFoot: false

    readonly property bool shown: Chats.toggles && !Chats.searching && !Chats.archive && Chats.state !== "loading"
    readonly property bool shared: Chats.sharing.length > 0
    visible: shown
    height: !shown ? 0 : shared ? 88 : 44
    Rectangle {
        visible: tabs.atFoot
        z: 1
        width: parent.width
        height: 1
        color: Theme.line
    }
    Item {
        width: parent.width
        TabLine {
            id: networks
            objectName: "network-line"
            width: parent.width
            chosen: Chats.tab
            // What hides chats is not out of sight.
            kept: [unread, groups].filter(toggle => toggle.current)
            Repeater {
                model: Chats.tabs
                TabButton {
                    required property var modelData
                    readonly property string key: modelData.id
                    objectName: "network-tab"
                    text: modelData.name
                    name: modelData.icon
                    count: Chats.counts[key] ?? 0
                    current: Chats.tab === key
                    Accessible.role: Accessible.PageTab
                    Accessible.selected: current
                    onClicked: Chats.tab = key
                }
            }
            Item {
                visible: Chats.tabs.length > 0
                width: 9
                height: 44
                Rectangle { anchors.centerIn: parent; width: 1; height: 20; color: Theme.line }
            }
            TabButton {
                id: unread
                objectName: "only-unread"
                shift: networks.shift(unread)
                text: T.of("Unread")
                current: Chats.unreadOnly
                Accessible.role: Accessible.CheckBox
                Accessible.checked: current
                onClicked: Chats.unreadOnly = !current
            }
            TabButton {
                id: groups
                objectName: "only-groups"
                shift: networks.shift(groups)
                text: T.of("Groups")
                current: Chats.groupsOnly
                Accessible.role: Accessible.CheckBox
                Accessible.checked: current
                onClicked: Chats.groupsOnly = !current
            }
        }
        TabLine {
            objectName: "account-line"
            visible: tabs.shared
            y: 44
            width: parent.width
            chosen: Chats.account
            Repeater {
                model: Chats.sharing
                TabButton {
                    required property var modelData
                    readonly property string key: modelData.id
                    objectName: "account-tab"
                    text: modelData.name
                    face: 28
                    current: Chats.account === key
                    Accessible.role: Accessible.PageTab
                    Accessible.selected: current
                    onClicked: Chats.account = key
                }
            }
        }
    }
}
