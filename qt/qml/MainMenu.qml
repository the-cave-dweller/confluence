// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
import QtQuick
import Confluence

// The button of the main menu.
IconButton {
    id: more
    objectName: "main-menu"
    name: "menu"
    text: T.of("Menu")
    onClicked: Ui.menu(more, [
        { text: T.of("Settings"), icon: "settings", run: () => App.act("settings") },
        { text: T.of("WhatsApp"), icon: "confluence-whatsapp-symbolic", run: () => Ui.host.show("add-account", "whatsapp") },
        { text: T.of("Sticker manager"), icon: "confluence-sticker-symbolic", run: () => App.act("stickers") },
        // There is a keyboard where there is room.
        ...(Ui.host.narrow ? [] : [{ text: T.of("Keyboard shortcuts"), icon: "keyboard", run: () => App.act("shortcuts") }]),
        { text: T.of("About Confluence"), icon: "info", run: () => App.act("about") },
    ])
}
