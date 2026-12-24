// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
import QtQuick
import QtQuick.Templates as Base
import Confluence

// The list of chats, with its search and the main menu.
Item {
    id: page
    signal wanted(string screen)

    function search() {
        searching.checked = true;
        field.forceActiveFocus();
    }
    function deselect() { view.forceActiveFocus(); }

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
        Txt {
            anchors.centerIn: parent
            text: "Confluence"
            font.weight: Font.Bold
            font.pixelSize: Theme.fontSize + 2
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

    Column {
        id: top
        anchors.top: header.bottom
        width: parent.width
        Rectangle {
            visible: Accounts.notice !== ""
            width: parent.width
            height: Math.max(48, notice.implicitHeight + 20)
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
            visible: searching.checked
            width: parent.width
            height: 56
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
        anchors { top: top.bottom; left: parent.left; right: parent.right; bottom: parent.bottom }
        model: Chats
        clip: true
        boundsBehavior: Flickable.StopAtBounds
        topMargin: 2
        bottomMargin: 6
        reuseItems: true
        Base.ScrollBar.vertical: Bar {}
        move: Transition { NumberAnimation { property: "y"; duration: Motion.normal } }
        displaced: Transition { NumberAnimation { property: "y"; duration: Motion.normal } }
        delegate: ChatRow { width: view.width }
    }

    // Nothing to list yet.
    Column {
        visible: Chats.empty
        anchors.centerIn: view
        width: Math.min(view.width - 48, 320)
        spacing: 14
        Icon { anchors.horizontalCenter: parent.horizontalCenter; name: "chat"; size: 72; color: Theme.dim }
        Txt {
            width: parent.width
            horizontalAlignment: Text.AlignHCenter
            font.pixelSize: Theme.fontSize + 5
            font.weight: Font.Bold
            text: Accounts.empty ? T.of("No accounts yet") : T.of("No chats yet")
        }
        Txt {
            width: parent.width
            horizontalAlignment: Text.AlignHCenter
            color: Theme.dim
            text: Accounts.empty ? T.of("Link a Matrix or WhatsApp account to start.") : T.of("Chats appear here as they sync.")
        }
        TextButton {
            visible: Accounts.empty
            anchors.horizontalCenter: parent.horizontalCenter
            suggested: true
            text: T.of("Add account")
            onClicked: page.wanted("add-account")
        }
    }
}
