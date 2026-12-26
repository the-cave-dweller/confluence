// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
import QtQuick
import Confluence

// What the whole window shows while there is no account: what this program is
// for, and the networks to begin with.
Rectangle {
    id: welcome
    // An account of that network is to be linked.
    signal chosen(string network)
    signal accountsWanted()

    color: Theme.window
    // Nothing goes through to what is behind it.
    MouseArea { anchors.fill: parent }
    Item {
        id: header
        width: parent.width
        height: 56
        Txt { anchors.centerIn: parent; text: "Confluence"; font.weight: Font.Bold; font.pixelSize: Theme.fontSize + 2; wrapMode: Text.NoWrap }
        MainMenu { anchors { right: parent.right; rightMargin: 6; verticalCenter: parent.verticalCenter } }
    }
    Notice { id: banner; y: header.height; onAccountsWanted: welcome.accountsWanted() }
    Item {
        anchors { top: banner.bottom; left: parent.left; right: parent.right; bottom: parent.bottom }
        Scroller {
            most: 420
            centered: true
            spacing: 24
            EmptyState {
                width: parent.width
                icon: "confluence-chat-symbolic"
                networks: SignIn.networks
                title: T.of("All your chats, together")
                help: T.of("WhatsApp, Telegram, Matrix and Beeper in one place, with the same stickers.")
            }
            Group {
                Repeater {
                    model: SignIn.networks
                    NetworkRow {
                        required property var modelData
                        objectName: "welcome-" + modelData.id
                        title: modelData.name
                        sign: modelData.icon
                        shade: modelData.color
                        onClicked: welcome.chosen(modelData.id)
                    }
                }
            }
        }
    }
}
