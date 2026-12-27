// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
import QtQuick
import Confluence

// The accounts, each with whether it is connected.
Scroller {
    id: page
    signal opened(string account)
    signal added()

    Group {
        ActionRow {
            title: T.of("WhatsApp")
            subtitle: T.of("Choose a WhatsApp connection")
            arrow: true
            name: "confluence-whatsapp-symbolic"
            onClicked: Ui.host.show("add-account", "whatsapp")
        }
    }
    Group {
        Repeater {
            model: Preferences.accountIds
            ActionRow {
                id: row
                required property string modelData
                readonly property var about: Preferences.accounts[modelData] ?? {}
                readonly property var connected: Preferences.rows["accounts.connect." + modelData]
                objectName: "account"
                implicitHeight: 72
                tappable: true
                title: about.name ?? ""
                subtitle: about.address ?? ""
                lines: 1
                lead: Component { NetworkCircle { name: row.about.icon ?? ""; color: row.about.color ?? Theme.dim } }
                Accessible.description: [subtitle, about.network, about.word].join(", ")
                onClicked: page.opened(modelData)
                StateLamp {
                    anchors.verticalCenter: parent.verticalCenter
                    rightPadding: 6
                    light: row.about.light ?? "off"
                    word: row.about.word ?? ""
                    most: Math.max(64, Math.round(row.width * 0.28))
                }
                Toggle {
                    objectName: "accounts.connect." + row.modelData
                    visible: row.connected !== undefined
                    enabled: !row.about.inactive
                    anchors.verticalCenter: parent.verticalCenter
                    on: row.connected?.on ?? false
                    Accessible.name: T.of("Connected") + ", " + row.title
                    onClicked: Settings.set(objectName, !on)
                }
            }
        }
        ActionRow {
            objectName: "add-account"
            tappable: true
            name: "plus"
            title: T.of("Add account")
            onClicked: page.added()
        }
    }
}
