// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
import QtQuick
import QtQuick.Templates as Base
import Confluence

Base.ApplicationWindow {
    id: window
    readonly property bool narrow: width < 700
    // On a narrow window: the conversation instead of the list.
    property bool inChat: false
    readonly property alias asker: asker
    readonly property alias menus: menus
    readonly property alias files: files

    title: Chat.open && !narrow && Chat.name ? Chat.name + " · Confluence" : "Confluence"
    width: 1040
    height: 720
    minimumWidth: 300
    minimumHeight: 360
    visible: false
    color: Theme.window
    font.pixelSize: Theme.fontSize
    Component.onCompleted: Ui.host = window

    function leaveChat() {
        inChat = false;
        list.deselect();
    }
    function show(screen) {
        const known = { "add-account": addAccount, "accounts": accounts, "stickers": stickers, "appearance": appearance, "about": about };
        if (!known[screen].item?.opened)
            known[screen].start();
    }

    Binding { target: App; property: "chatShown"; value: Chat.open && (!window.narrow || window.inChat) }
    Connections {
        target: App
        function onToast(text) { toaster.show(text); }
        function onWanted(screen) { window.show(screen); }
        function onChatWanted() { window.inChat = true; }
    }
    Connections {
        target: Chat
        function onOpened() {
            if (!Chat.open)
                window.inChat = false;
        }
    }

    // The mobile Back key, and Escape, go back to the list.
    Shortcut {
        sequences: ["Back", "Esc"]
        enabled: window.narrow && window.inChat
        onActivated: window.leaveChat()
    }
    Shortcut { sequences: [StandardKey.Quit]; onActivated: App.act("quit") }
    Shortcut {
        sequences: [StandardKey.Find]
        enabled: !window.narrow || !window.inChat
        onActivated: list.search()
    }

    ChatListPage {
        id: list
        width: window.narrow ? window.width : Math.max(290, Math.min(380, Math.round(window.width * 0.34)))
        height: window.height
        x: window.narrow && window.inChat ? -width / 4 : 0
        visible: !window.narrow || conversation.x > 0
        onWanted: screen => window.show(screen)
        Behavior on x {
            enabled: window.narrow
            NumberAnimation { duration: 180; easing.type: Easing.OutCubic }
        }
    }
    Rectangle {
        visible: !window.narrow
        x: list.width
        width: 1
        height: window.height
        color: Theme.line
    }
    ChatPage {
        id: conversation
        x: !window.narrow ? list.width + 1 : window.inChat ? 0 : window.width
        width: window.narrow ? window.width : window.width - list.width - 1
        height: window.height
        visible: x < window.width
        canGoBack: window.narrow
        onBack: window.leaveChat()
        Behavior on x {
            enabled: window.narrow
            NumberAnimation { duration: 180; easing.type: Easing.OutCubic }
        }
    }

    Asker { id: asker }
    AppMenu { id: menus }
    Files { id: files }
    Toaster { id: toaster }
    CallScreen {}

    // Each screen is made when it is opened and dropped when it closes.
    component Screen: Loader {
        id: screen
        active: false
        function start() {
            active = true;
            item.open();
        }
        Connections {
            target: screen.item
            function onClosed() { Qt.callLater(() => screen.active = false); }
        }
    }
    Screen { id: addAccount; sourceComponent: Component { AddAccount {} } }
    Screen { id: accounts; sourceComponent: Component { AccountsDialog { onAdd: window.show("add-account") } } }
    Screen { id: stickers; sourceComponent: Component { StickerManager {} } }
    Screen { id: appearance; sourceComponent: Component { Appearance {} } }
    Screen { id: about; sourceComponent: Component { About {} } }
}
