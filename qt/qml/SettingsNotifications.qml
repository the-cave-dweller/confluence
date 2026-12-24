// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
import QtQuick
import Confluence

Scroller {
    Group {
        SwitchRow { setting: "notifications.enabled"; title: T.of("Notify new messages") }
        SwitchRow { setting: "notifications.preview"; title: T.of("Show the message text") }
        SwitchRow { setting: "notifications.sound"; title: T.of("Sound and vibration"); about: T.of("For messages. Calls ring unless \"Incoming calls\" is off") }
        PickRow { setting: "notifications.groups"; title: T.of("Groups") }
        SwitchRow { setting: "notifications.calls"; title: T.of("Incoming calls") }
    }
    Group {
        // With one account the switch of all of them does.
        visible: Preferences.accountIds.length > 1
        title: T.of("Accounts")
        Repeater {
            model: Preferences.accountIds
            SwitchRow {
                required property string modelData
                readonly property var account: Preferences.accounts[modelData]
                setting: "notifications.accounts." + modelData
                title: (account?.network ?? "") + " · " + (account?.address ?? "")
            }
        }
    }
}
