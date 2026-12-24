// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
import QtQuick
import QtQuick.Templates as Base
import Confluence

// The list of chats, with its search, the tabs of the networks and the main
// menu.
Item {
    id: page
    // Whether the tabs are at the foot of the list, where the thumb is.
    property bool narrow: false
    // Where short notes go when the list is all there is: over the tabs.
    readonly property Item ground: view
    signal wanted(string screen)

    function search() {
        searching.checked = true;
        field.forceActiveFocus();
    }
    function deselect() { view.forceActiveFocus(); }
    // The keys go from tab to tab, which are not there while searching.
    function turn(run) {
        searching.checked = false;
        field.clear();
        run();
    }

    Item {
        id: header
        width: parent.width
        height: 56
        IconButton {
            id: searching
            objectName: "search"
            x: 6
            anchors.verticalCenter: parent.verticalCenter
            checkable: true
            name: "search"
            text: T.of("Search")
            onToggled: {
                if (checked)
                    field.forceActiveFocus();
                else
                    field.clear();
            }
        }
        Column {
            anchors { left: searching.right; right: more.left; margins: 6; verticalCenter: parent.verticalCenter }
            Txt {
                width: parent.width
                horizontalAlignment: Text.AlignHCenter
                text: "Confluence"
                font.weight: Font.Bold
                font.pixelSize: Theme.fontSize + 2
                wrapMode: Text.NoWrap
                elide: Text.ElideRight
            }
            // How the connections are. The names are cut when there is no
            // room, and never the word that says what is wrong with them.
            Row {
                id: connections
                objectName: "connections"
                readonly property string text: Accounts.troubled ? Accounts.troubled + ": " + Accounts.trouble : Accounts.trouble
                visible: Accounts.trouble !== ""
                anchors.horizontalCenter: parent.horizontalCenter
                Accessible.role: Accessible.StaticText
                Accessible.name: text
                Txt {
                    id: troubled
                    width: Math.min(implicitWidth, connections.parent.width - trouble.width)
                    text: Accounts.troubled
                    color: Theme.dim
                    font.pixelSize: Theme.small
                    wrapMode: Text.NoWrap
                    elide: Text.ElideRight
                }
                Txt {
                    id: trouble
                    text: Accounts.troubled ? ": " + Accounts.trouble : Accounts.trouble
                    color: Theme.dim
                    font.pixelSize: Theme.small
                    wrapMode: Text.NoWrap
                }
                HoverHandler { id: over }
                // All the names, for whoever has a mouse.
                Loader {
                    active: over.hovered && troubled.truncated
                    sourceComponent: Tip { parent: connections; text: connections.text; visible: true }
                }
            }
        }
        IconButton {
            id: more
            objectName: "main-menu"
            anchors { right: parent.right; rightMargin: 6; verticalCenter: parent.verticalCenter }
            name: "menu"
            text: T.of("Menu")
            onClicked: Ui.menu(more, [
                { text: T.of("Add account"), icon: "plus", run: () => page.wanted("add-account") },
                { text: T.of("Accounts"), icon: "person", run: () => page.wanted("accounts") },
                { text: T.of("Sticker manager"), icon: "confluence-sticker-symbolic", run: () => page.wanted("stickers") },
                { text: T.of("Appearance"), icon: "brush", run: () => page.wanted("appearance") },
                { text: T.of("About Confluence"), icon: "info", run: () => page.wanted("about") },
            ])
        }
    }

    NetworkTabs {
        id: tabs
        width: parent.width
        y: page.narrow ? page.height - height : header.height
        atFoot: page.narrow
    }

    // Not a Column: that one keeps its height when the last of them goes while
    // the page is out of sight.
    Item {
        id: top
        y: header.height + (page.narrow ? 0 : tabs.height)
        width: parent.width
        height: box.y + box.height
        Rectangle {
            id: banner
            objectName: "notice"
            // The page below says it, or it is still early to say so.
            readonly property bool shown: Accounts.notice !== "" && !(Accounts.unreachable && (Chats.state === "loading" || Chats.state === "away"))
            visible: shown
            width: parent.width
            height: shown ? Math.max(48, notice.implicitHeight + 20) : 0
            color: Qt.alpha(Theme.accent, 0.18)
            Txt {
                id: notice
                anchors { left: parent.left; leftMargin: 14; right: fix.left; rightMargin: 8; verticalCenter: parent.verticalCenter }
                text: Accounts.notice
                font.pixelSize: Theme.small
            }
            TextButton {
                id: fix
                anchors { right: parent.right; rightMargin: 4; verticalCenter: parent.verticalCenter }
                visible: text !== ""
                width: visible ? implicitWidth : 0
                plain: true
                text: Accounts.noticeAction
                // A locked account goes straight to its recovery key; anything
                // else is sorted out in the accounts list.
                onClicked: {
                    const locked = Accounts.noticeLocked;
                    if (locked)
                        Ui.prompt(T.of("Unlock encrypted history"), T.of("Enter the account's recovery key to read encrypted messages on this device."),
                            T.of("Recovery key"), true, T.of("Unlock"), key => Accounts.unlock(locked, key));
                    else
                        page.wanted("accounts");
                }
            }
        }
        Item {
            id: box
            visible: searching.checked
            y: banner.height
            width: parent.width
            height: searching.checked ? 56 : 0
            SearchField {
                id: field
                objectName: "search-field"
                anchors { left: parent.left; right: parent.right; margins: 10; verticalCenter: parent.verticalCenter }
                hint: T.of("Search")
                onTextChanged: Chats.query = text
                Keys.onEscapePressed: {
                    clear();
                    searching.checked = false;
                }
            }
        }
    }

    ListView {
        id: view
        objectName: "chats"
        anchors { top: top.bottom; topMargin: 2; left: parent.left; right: parent.right; bottom: parent.bottom; bottomMargin: page.narrow ? tabs.height : 0 }
        visible: Chats.state === "list"
        model: Chats
        clip: true
        boundsBehavior: Flickable.StopAtBounds
        bottomMargin: 6
        reuseItems: true
        Base.ScrollBar.vertical: Bar {}
        move: Transition { NumberAnimation { property: "y"; duration: Motion.normal } }
        displaced: Transition { NumberAnimation { property: "y"; duration: Motion.normal } }
        delegate: ChatRow { width: view.width }
        Connections {
            target: Chats
            function onChosen() { view.positionViewAtBeginning(); }
        }
    }

    Placeholders {
        objectName: "placeholders"
        anchors.fill: view
        visible: Chats.state === "loading"
    }

    // What there is instead of a list.
    Column {
        id: instead
        objectName: "instead"
        readonly property var about: ({
            "away": { icon: "offline", title: T.of("Confluence is not running"), action: T.of("Try again"), run: () => App.tryAgain() },
            "no-accounts": { icon: "chat", title: T.of("No accounts yet"), words: T.of("Link a Matrix or WhatsApp account to start."),
                action: T.of("Add account"), suggested: true, run: () => page.wanted("add-account") },
            "no-chats": { icon: "chat", title: T.of("No chats yet"), words: T.of("Chats appear here as they sync.") },
            "nothing": { icon: Chats.icon, title: Chats.nothing, action: T.of("Show all"), run: () => Chats.showAll() },
        })[Chats.state] ?? null
        visible: about !== null
        anchors.centerIn: view
        width: Math.min(view.width - 48, 320)
        spacing: 14
        Icon { anchors.horizontalCenter: parent.horizontalCenter; name: instead.about?.icon ?? ""; size: 72; color: Theme.dim }
        Txt {
            width: parent.width
            horizontalAlignment: Text.AlignHCenter
            font.pixelSize: Theme.fontSize + 5
            font.weight: Font.Bold
            text: instead.about?.title ?? ""
        }
        Txt {
            visible: text !== ""
            width: parent.width
            horizontalAlignment: Text.AlignHCenter
            color: Theme.dim
            text: instead.about?.words ?? ""
        }
        TextButton {
            objectName: "instead-action"
            visible: text !== ""
            anchors.horizontalCenter: parent.horizontalCenter
            suggested: instead.about?.suggested ?? false
            text: instead.about?.action ?? ""
            onClicked: instead.about.run()
        }
    }
}
