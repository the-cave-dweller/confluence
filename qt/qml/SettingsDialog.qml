// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
import QtQuick
import Confluence

// The settings: a list of pages and the one that was picked, side by side where
// there is room, and one after the other on a phone.
AppDialog {
    id: dialog
    // The page that was picked, nothing for the list, and the account whose
    // page is over the one with all of them.
    property string page
    property string account
    readonly property string shown: page || (narrow ? "" : Preferences.pages[0] ?? "")
    readonly property bool deep: account !== "" && shown === "accounts"
    signal add()
    signal relink(string page)

    title: deep ? Preferences.accounts[account]?.network ?? "" : narrow && shown ? Preferences.about[shown].title : T.of("Settings")
    wide: 820
    tall: 640
    canGoBack: deep || narrow && shown !== ""
    onGoBack: {
        if (deep)
            account = "";
        else
            page = "";
    }
    // To a page by its id; any other leads to the list.
    function go(to) {
        account = "";
        page = Preferences.pages.includes(to) ? to : "";
    }
    onAboutToShow: {
        Settings.ask();
        Storage.watched = true;
    }
    onAboutToHide: Storage.watched = false

    Connections {
        target: Preferences
        // It leaves with the account, and with a daemon that has no such page.
        function onChanged() {
            if (dialog.account && !Preferences.accountIds.includes(dialog.account))
                dialog.account = "";
            if (dialog.page && !Preferences.pages.includes(dialog.page))
                dialog.page = "";
        }
    }

    Item {
        id: stack
        anchors.fill: parent
        clip: true
        readonly property int side: dialog.narrow ? width : 260

        Scroller {
            id: index
            objectName: "settings-index"
            anchors.fill: undefined
            x: dialog.narrow && dialog.shown ? -width / 4 : 0
            width: stack.side
            height: stack.height
            visible: !dialog.narrow || sheet.x > 0
            Behavior on x { enabled: dialog.narrow; NumberAnimation { duration: Motion.normal; easing.type: Easing.OutCubic } }
            Rectangle {
                width: parent.width
                height: list.height
                radius: 12
                color: dialog.narrow ? Theme.card : "transparent"
                Rows {
                    id: list
                    Repeater {
                        model: Preferences.pages
                        ActionRow {
                            id: entry
                            required property string modelData
                            readonly property var about: Preferences.about[modelData]
                            objectName: "page-" + modelData
                            tappable: true
                            arrow: dialog.narrow
                            current: !dialog.narrow && dialog.shown === modelData
                            last: !dialog.narrow || parent?.tail === entry
                            name: about.icon
                            title: about.title
                            subtitle: about.summary
                            Accessible.role: dialog.narrow ? Accessible.Button : Accessible.ListItem
                            Accessible.selected: current
                            onClicked: dialog.go(modelData)
                        }
                    }
                }
            }
        }
        Rectangle { visible: !dialog.narrow; x: stack.side; width: 1; height: parent.height; color: Theme.line }

        // One over the list on a phone, or over the page before it.
        component Layer: Rectangle {
            id: layer
            property bool there: false
            property Component content
            readonly property int from: dialog.narrow ? 0 : stack.side + 1
            x: there ? from : stack.width
            width: stack.width - from
            height: stack.height
            visible: x < stack.width
            color: dialog.narrow ? Theme.window : "transparent"
            Behavior on x { enabled: dialog.narrow; NumberAnimation { duration: Motion.normal; easing.type: Easing.OutCubic } }
            // What it shows stays while it moves away.
            property Component kept
            onContentChanged: if (content) kept = content
            onVisibleChanged: if (!visible && !content) kept = null
            // Nothing below is to be touched through it.
            MouseArea { anchors.fill: parent }
            Loader { anchors.fill: parent; sourceComponent: layer.kept }
        }
        Layer {
            id: sheet
            there: dialog.shown !== ""
            enabled: !dialog.deep
            opacity: dialog.deep && !dialog.narrow ? 0 : 1
            content: !dialog.shown ? null : ({ rows: dialog.pages[dialog.shown], older: older, away: away, waiting: waiting })[Preferences.about[dialog.shown].standing]
        }
        Layer {
            there: dialog.deep
            content: dialog.deep ? one : null
        }
    }

    readonly property var pages: ({ general: general, notifications: notifications, media: media, storage: storage, privacy: privacy, appearance: appearance, accounts: accounts })
    Component { id: general; SettingsGeneral {} }
    Component { id: notifications; SettingsNotifications {} }
    Component { id: media; SettingsMedia {} }
    Component { id: storage; SettingsStorage {} }
    Component { id: privacy; SettingsPrivacy {} }
    Component { id: appearance; Appearance {} }
    Component {
        id: accounts
        SettingsAccounts {
            onOpened: account => dialog.account = account
            onAdded: dialog.add()
        }
    }
    Component {
        id: one
        SettingsAccount {
            // The one it was opened for, also while it moves away.
            Component.onCompleted: account = dialog.account
            onRelinked: page => dialog.relink(page)
        }
    }

    // What there is instead of a page.
    component Instead: Item {
        default property alias parts: column.data
        Column {
            id: column
            anchors.centerIn: parent
            width: Math.min(parent.width - 48, 360)
            spacing: 14
        }
    }
    component Words: Txt { width: parent.width; horizontalAlignment: Text.AlignHCenter }
    Component { id: waiting; Instead { Spinner { anchors.horizontalCenter: parent.horizontalCenter } } }
    Component {
        id: away
        Instead {
            Icon { anchors.horizontalCenter: parent.horizontalCenter; name: "offline"; size: 64; color: Theme.dim }
            Words { objectName: "settings-away"; text: T.of("Background service not reachable"); font.pixelSize: Theme.fontSize + 4; font.weight: Font.Bold }
        }
    }
    Component {
        id: older
        Instead {
            Component.onCompleted: Preferences.lookForCalls()
            Icon { anchors.horizontalCenter: parent.horizontalCenter; name: "retry"; size: 64; color: Theme.dim }
            Words { objectName: "settings-older"; text: T.of("The background service is from an older version"); font.pixelSize: Theme.fontSize + 4; font.weight: Font.Bold }
            Words { text: T.of("Restart it to use these settings. Messages are not lost.") }
            TextButton {
                objectName: "settings-restart"
                anchors.horizontalCenter: parent.horizontalCenter
                suggested: true
                // Not in the middle of a call, also one that began since.
                enabled: Preferences.replaceable
                text: T.of("Restart the service")
                onClicked: Preferences.replaceDaemon()
            }
        }
    }
}
