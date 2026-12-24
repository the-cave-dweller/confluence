// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
import QtQuick
import Confluence

// One account: how it is doing, and what can be done about it.
Scroller {
    id: page
    property string account
    readonly property var about: Preferences.accounts[account] ?? {}
    readonly property var lines: about.rows ?? {}
    readonly property bool leaving: Accounts.leaving.includes(account)
    signal relinked(string page)

    Column {
        width: parent.width
        spacing: 6
        Avatar { anchors.horizontalCenter: parent.horizontalCenter; size: 96; name: page.about.name ?? "" }
        Txt {
            width: parent.width
            topPadding: 6
            text: page.about.name ?? ""
            font.pixelSize: Theme.fontSize + 6
            font.weight: Font.Bold
            horizontalAlignment: Text.AlignHCenter
        }
        Txt { width: parent.width; text: page.about.address ?? ""; color: Theme.dim; horizontalAlignment: Text.AlignHCenter }
        StateLamp { objectName: "account-state"; anchors.horizontalCenter: parent.horizontalCenter; most: parent.width - 20; light: page.about.light ?? "off"; word: page.about.word ?? "" }
        Txt {
            objectName: "account-problem"
            visible: text !== ""
            width: parent.width
            text: page.about.problem ?? ""
            color: Theme.error
            horizontalAlignment: Text.AlignHCenter
        }
        Item {
            visible: page.lines.relink !== undefined
            width: parent.width
            height: relink.height + 8
            TextButton {
                id: relink
                objectName: "relink"
                anchors { horizontalCenter: parent.horizontalCenter; bottom: parent.bottom }
                suggested: true
                text: T.of("Link again")
                onClicked: page.relinked(page.about.signIn)
            }
        }
    }
    Group {
        visible: page.lines.networks !== undefined
        title: T.of("Networks")
        Repeater {
            model: page.about.networks ?? []
            ActionRow {
                id: behind
                required property var modelData
                objectName: "bridge"
                title: modelData.name
                subtitle: modelData.detail
                lead: Component { NetworkCircle { size: 32; name: behind.modelData.icon; color: behind.modelData.color } }
                StateLamp { anchors.verticalCenter: parent.verticalCenter; rightPadding: 6; light: behind.modelData.light; word: behind.modelData.word }
            }
        }
    }
    Group {
        visible: page.lines.reconnect !== undefined || page.lines.unlock !== undefined
        ActionRow {
            objectName: "reconnect"
            visible: page.lines.reconnect !== undefined
            tappable: true
            name: "retry"
            title: T.of("Reconnect")
            subtitle: page.lines.reconnect?.note ?? ""
            greyed: page.lines.reconnect?.greyed ?? false
            onClicked: Accounts.reconnect(page.account)
        }
        ActionRow {
            objectName: "unlock"
            visible: page.lines.unlock !== undefined
            tappable: true
            name: "lock"
            title: T.of("Unlock encrypted history")
            onClicked: Ui.unlock(page.account)
        }
        SwitchRow {
            setting: "notifications.accounts." + page.account
            line: page.lines[setting]
            name: "bell"
            title: T.of("Notifications")
        }
    }
    TextButton {
        objectName: "remove-account"
        visible: page.lines.remove !== undefined
        anchors.horizontalCenter: parent.horizontalCenter
        destructive: true
        enabled: !page.leaving
        text: T.of("Remove account")
        onClicked: {
            const account = page.account;
            Ui.ask(T.of("Remove account?"), T.of("This signs the account out here and deletes its messages from this device."), T.of("Remove"), true, () => Accounts.remove(account));
        }
    }
    Spinner { visible: page.leaving; anchors.horizontalCenter: parent.horizontalCenter; size: 28 }
}
