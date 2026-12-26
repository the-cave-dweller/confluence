// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
import QtQuick
import Confluence

AppDialog {
    title: T.of("About Confluence")
    wide: 380
    snug: true
    within: about.contentHeight
    Scroller {
        id: about
        spacing: 12
        Image {
            anchors.horizontalCenter: parent.horizontalCenter
            source: "qrc:/icons/app.confluence.Confluence.svg"
            sourceSize: Qt.size(112 * Screen.devicePixelRatio, 112 * Screen.devicePixelRatio)
            width: 112
            height: 112
        }
        Txt {
            width: parent.width
            horizontalAlignment: Text.AlignHCenter
            text: "Confluence"
            font.pixelSize: Theme.fontSize + 8
            font.weight: Font.Bold
        }
        Txt { width: parent.width; horizontalAlignment: Text.AlignHCenter; color: Theme.dim; text: T.fill("Version {}", App.version) }
        Txt { width: parent.width; horizontalAlignment: Text.AlignHCenter; text: T.of("Messaging for Matrix, WhatsApp and Telegram") }
        Txt { width: parent.width; horizontalAlignment: Text.AlignHCenter; color: Theme.dim; font.pixelSize: Theme.small; text: T.of("Licence: Reserved Commerce Covenant 1.0 · personal, non-commercial use") }
    }
}
