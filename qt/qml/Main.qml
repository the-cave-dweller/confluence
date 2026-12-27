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
    readonly property alias emojis: emojis
    // The keyboard is in a field that is not the one of the conversation.
    readonly property bool typesElsewhere: activeFocusItem?.selectedText !== undefined
    // Where the list and the conversation begin: under the bar of a call and
    // that of the player, as far as each of them is there. By whole points: a
    // list goes to one each time its height changes, and would drift away.
    property int called: call.shown ? call.height : 0
    property int played: player.shown ? player.height : 0
    readonly property int below: called + played
    Behavior on called { NumberAnimation { duration: Motion.normal; easing.type: Easing.OutCubic } }
    Behavior on played { NumberAnimation { duration: Motion.normal; easing.type: Easing.OutCubic } }
    // Where short notes go when nothing covers the window.
    readonly property Item ground: welcome.visible ? contentItem : App.chatShown ? conversation.ground : narrow ? list.ground : contentItem
    // Whether the user still looks at the conversation and at nothing else.
    readonly property bool idle: App.chatShown && active && !covered
    readonly property bool covered: viewer.active || Ui.covers.length > 0 || asker.opened || menus.opened
    // Whether the chats are there for the keys.
    readonly property bool listed: !covered && !welcome.visible
    // Whether there are tabs to go through with them.
    readonly property bool tabbed: (!narrow || !inChat) && listed && Chats.tabs.length > 0

    title: Chat.open && !narrow && Chat.name ? Chat.name + " · Confluence" : "Confluence"
    // The usual size: the one it was left with is given to it before it shows.
    width: 1000
    height: 700
    minimumWidth: 300
    minimumHeight: 360
    visible: false
    color: Theme.window
    font.pixelSize: Theme.fontSize
    Component.onCompleted: Ui.host = window
    // What nobody else takes is for the list: it leaves the search and the
    // archive, and on a desktop what is written is searched for.
    contentItem.focus: true
    contentItem.Keys.onPressed: event => {
        if (!listed || (narrow && inChat))
            return;
        if (list.deep && (event.key === Qt.Key_Escape || event.key === Qt.Key_Back)) {
            event.accepted = true;
            list.stepBack();
        } else if (!narrow) {
            list.type(event);
        }
    }

    function leaveChat() {
        inChat = false;
        list.deselect();
    }
    // `page`: where to open it, for a screen that has several.
    function show(screen, page) {
        // It can be asked for from outside, too, when there is no account for it.
        if (screen === "new-chat" && !NewChat.able)
            return;
        const known = { "add-account": addAccount, "settings": settings, "stickers": stickers, "about": about, "new-chat": newChat,
            "shortcuts": shortcuts };
        if (!known[screen].item?.opened)
            known[screen].start(page);
        else if (screen === "settings")
            settings.item.go(page);
    }

    // Shows a picture or a video, among those of the conversation or of `list`.
    function view(message, list) {
        if (viewer.active)
            return;
        viewer.before = activeFocusItem;
        viewer.active = true;
        viewer.item.open(message, list);
    }
    // `about`: what `menuOf` says of a message.
    function forward(about) {
        forwarding.start();
        forwarding.item.about = about;
    }
    function details(about) {
        detailing.start();
        detailing.item.lines = about.details;
    }

    Binding { target: App; property: "chatShown"; value: Chat.open && (!window.narrow || window.inChat) }
    Connections {
        target: App
        function onToast(text, brief) { toaster.show(text, brief); }
        function onOffered(text, number) { toaster.show(text, false, { text: T.of("Try again"), run: () => App.again(number) }); }
        function onWanted(screen, page) { window.show(screen, page); }
        function onChatWanted() { window.inChat = true; }
    }
    Connections {
        target: Library
        function onTookOff(text, key, network) { toaster.show(text, false, { text: T.of("Undo"), run: () => Library.setOnNetwork(key, network, true) }); }
    }
    Connections {
        target: Chat
        function onClosed() { window.inChat = false; }
        // What was asked for a while ago opens only if nothing else did.
        function onViewerWanted(message, late) {
            if (!late || window.idle)
                window.view(message);
        }
        function onFileWanted(path, late) {
            if (!late || window.idle)
                App.openFile(path);
        }
    }

    Connections {
        target: Outgoing
        function onOffered() { sending.start(); }
    }
    Connections {
        target: ChatInfo
        function onBegun(account, chat) { window.begin(account, chat); }
    }

    // The mobile Back key, and Escape, go back to the messages and from there
    // to the list. Escape gives up an answer or a change on the way.
    readonly property bool goesBack: ((narrow && inChat) || conversation.goesBack) && !viewer.active
    readonly property bool answers: App.chatShown && listed && !list.deep && !conversation.goesBack && Chat.bar.who !== undefined
    function goBack() {
        if (conversation.goesBack)
            conversation.stepBack();
        else
            leaveChat();
    }
    Shortcut {
        sequence: "Back"
        enabled: window.goesBack
        onActivated: window.goBack()
    }
    Shortcut {
        sequence: "Esc"
        enabled: window.goesBack || window.answers
        onActivated: window.answers ? Chat.leaveBar() : window.goBack()
    }
    Shortcut { sequences: [StandardKey.Quit]; onActivated: App.act("quit") }
    Shortcut {
        sequence: "Ctrl+,"
        enabled: !window.covered
        onActivated: App.act("settings")
    }
    Shortcut {
        sequences: [StandardKey.New]
        enabled: !window.covered && NewChat.able
        onActivated: App.act("new-chat")
    }
    Shortcut {
        // With Shift the sign has another name on some systems.
        sequences: ["Ctrl+?", "Ctrl+Shift+?"]
        enabled: !window.covered
        onActivated: App.act("shortcuts")
        onActivatedAmbiguously: App.act("shortcuts")
    }
    // From anywhere: a phone goes back to the list for it.
    Shortcut {
        sequences: ["Ctrl+K", StandardKey.Find]
        enabled: window.listed
        onActivated: {
            if (window.narrow && window.inChat)
                window.leaveChat();
            list.search();
        }
    }
    Shortcut {
        sequence: "Alt+Up"
        enabled: window.listed
        onActivated: window.goBeside(false)
    }
    Shortcut {
        sequence: "Alt+Down"
        enabled: window.listed
        onActivated: window.goBeside(true)
    }
    // The first one is the tab with everything.
    Repeater {
        model: 9
        Item {
            id: place
            required property int index
            Shortcut {
                sequence: "Ctrl+" + (place.index + 1)
                enabled: window.tabbed && place.index < Chats.tabs.length
                onActivated: list.turn(() => Chats.goTo(place.index))
            }
        }
    }
    Shortcut {
        sequences: ["Ctrl+Tab"]
        enabled: window.tabbed
        onActivated: list.turn(() => Chats.goBeside(true))
    }
    Shortcut {
        // With Shift the key has another name on most systems.
        sequences: ["Ctrl+Shift+Backtab", "Ctrl+Shift+Tab"]
        enabled: window.tabbed
        onActivated: list.turn(() => Chats.goBeside(false))
        onActivatedAmbiguously: list.turn(() => Chats.goBeside(false))
    }

    // The chat after the open one in the list, or before it.
    function goBeside(forward) {
        const next = Chats.beside(App.chatShown ? Chat.account : "", App.chatShown ? Chat.chat : "", forward);
        if (next.chat === undefined)
            return;
        list.bringUp(next.row);
        App.pickChat(next.account, next.chat);
    }

    // Opens a conversation that was just begun: what was searched for is found.
    function begin(account, chat) {
        list.endSearch();
        App.openChat(account, chat);
    }
    function showMessage(account, chat, message) {
        App.openChat(account, chat);
        // A chat that is no longer in the list is not there to be shown.
        if (Chat.is(account, chat))
            Chat.reach(message);
    }

    ChatListPage {
        id: list
        width: window.narrow ? window.width : Math.max(300, Math.min(420, Math.round(window.width * 0.32)))
        y: window.below
        height: window.height - y
        // By whole points here, too: what is as wide as the page would not be as
        // wide by a hair.
        property int at: window.narrow && window.inChat ? -width / 4 : 0
        x: at
        visible: (!window.narrow || conversation.x > 0) && !welcome.visible
        enabled: !viewer.active
        narrow: window.narrow
        onWanted: (screen, page) => window.show(screen, page)
        onMessageWanted: (account, chat, message) => window.showMessage(account, chat, message)
        Behavior on at {
            enabled: window.narrow
            NumberAnimation { duration: Motion.normal; easing.type: Easing.OutCubic }
        }
    }
    Rectangle {
        visible: !window.narrow
        x: list.width
        y: window.below
        width: 1
        height: window.height - y
        color: Theme.line
    }
    ChatPage {
        id: conversation
        property int at: !window.narrow ? list.width + 1 : window.inChat ? 0 : window.width
        x: at
        width: window.narrow ? window.width : window.width - list.width - 1 - aside.width
        y: window.below
        height: window.height - y
        visible: x < window.width && !welcome.visible
        enabled: !viewer.active
        canGoBack: window.narrow
        onBack: window.leaveChat()
        Behavior on at {
            enabled: window.narrow
            NumberAnimation { duration: Motion.normal; easing.type: Easing.OutCubic }
        }
    }

    Aside {
        id: aside
        conversation: conversation
        kind: window.narrow ? "page" : window.width < 1200 ? "dialog" : "pane"
        anchors.right: parent.right
        y: window.below
        height: window.height - y
        enabled: !viewer.active
        onAddWanted: adding.start()
    }

    Welcome {
        id: welcome
        objectName: "welcome"
        visible: Chats.state === "no-accounts"
        y: window.below
        width: window.width
        height: window.height - y
        enabled: visible && !viewer.active
        onChosen: network => window.show("add-account", network)
        onAccountsWanted: window.show("settings", "accounts")
    }

    PlayerBar {
        id: player
        width: window.width
        y: window.below - height
        visible: window.played > 0
        z: 1
        enabled: shown && !viewer.active
        onWanted: (account, chat, message) => window.showMessage(account, chat, message)
    }
    // Over that one, which comes out from under it.
    CallBar {
        id: call
        width: window.width
        y: window.called - height
        visible: window.called > 0
        z: 1
        narrow: window.narrow
        enabled: shown && !viewer.active
    }

    // What it covers is disabled: a finger on a picture must not scroll the
    // messages below it.
    Loader {
        id: viewer
        // What had the keyboard, and gets it back.
        property Item before: null
        anchors.fill: parent
        z: 2
        active: false
        sourceComponent: Viewer {}
        Connections {
            target: viewer.item
            function onClosed() {
                Qt.callLater(() => {
                    viewer.active = false;
                    viewer.before?.forceActiveFocus();
                });
            }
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
        // `page`: where it opens, for one that has several.
        function start(page) {
            active = true;
            if (page)
                item.go(page);
            item.open();
        }
        Connections {
            target: screen.item
            // Unless it was opened again right after.
            function onClosed() { Qt.callLater(() => { if (!screen.item?.visible) screen.active = false; }); }
        }
    }
    function official(action, file) {
        if (!androidView.active) androidView.start({action: action, file: file});
    }
    Screen { id: androidView; sourceComponent: Component { OfficialDialog {} } }
    Screen { id: addAccount; sourceComponent: Component { AddAccount {} } }
    Screen {
        id: settings
        sourceComponent: Component {
            SettingsDialog {
                onAdd: window.show("add-account")
                onRelink: page => window.show("add-account", page)
            }
        }
    }
    Screen { id: stickers; sourceComponent: Component { StickerManager {} } }
    Screen { id: about; sourceComponent: Component { About {} } }
    Screen { id: shortcuts; sourceComponent: Component { Shortcuts {} } }
    Screen {
        id: newChat
        sourceComponent: Component {
            NewChatDialog {
                onBegun: (account, chat) => window.begin(account, chat)
            }
        }
    }
    Screen { id: adding; sourceComponent: Component { AddMembers {} } }
    Screen { id: forwarding; sourceComponent: Component { ForwardDialog {} } }
    Screen { id: detailing; sourceComponent: Component { Details {} } }
    Screen { id: sending; sourceComponent: Component { SendPreview {} } }
    Screen {
        id: emojis
        sourceComponent: Component { EmojiDialog {} }
        function choose(run) {
            start();
            item.run = run;
        }
    }
}
