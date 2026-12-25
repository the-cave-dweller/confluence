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
    // How the rows are laid out. Letters larger than usual make them higher.
    readonly property var measure: {
        const measure = Chats.measure(narrow, Theme.compact);
        const line = Math.max(20, Math.ceil(letters.height));
        return { avatar: measure.avatar, line: line, height: Math.max(measure.height, 2 * line + 13) };
    }
    // The archived chats are on it, and no search over them.
    readonly property bool archive: Chats.archive && !Chats.searching
    // Whether a conversation can be begun with the button over the list.
    readonly property bool round: narrow && NewChat.able && !searching.checked && !Chats.archive && ["list", "nothing", "no-chats"].includes(Chats.state)
    // Whether there is something to go back from.
    readonly property bool deep: searching.checked || Chats.archive
    signal wanted(string screen, string page)
    // A message that was found is to be shown in its conversation.
    signal messageWanted(string account, string chat, string message)

    FontMetrics { id: letters; font.family: Qt.application.font.family; font.pixelSize: Theme.fontSize }

    function search() {
        searching.checked = true;
        field.forceActiveFocus();
    }
    function endSearch() {
        searching.checked = false;
        field.clear();
    }
    // Leaves the search, and then the archive.
    function stepBack() {
        if (searching.checked)
            endSearch();
        else
            Chats.archive = false;
    }
    // What is written while no field has the keyboard is searched for.
    function type(event) {
        if (event.modifiers & (Qt.ControlModifier | Qt.AltModifier | Qt.MetaModifier) || !/^[^\s\x00-\x1f\x7f]+$/.test(event.text))
            return;
        event.accepted = true;
        search();
        field.cursorPosition = field.length;
        field.insert(field.length, event.text);
    }
    function deselect() { view.forceActiveFocus(); }
    // The keys go from tab to tab, which are not there while searching.
    function turn(run) {
        endSearch();
        run();
    }

    Item {
        id: header
        width: parent.width
        height: 56
        IconButton {
            id: back
            objectName: "archive-back"
            x: 6
            anchors.verticalCenter: parent.verticalCenter
            visible: page.archive
            name: "back"
            text: T.of("Back")
            onClicked: Chats.archive = false
        }
        IconButton {
            id: searching
            objectName: "search"
            x: back.visible ? back.x + back.width : 6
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
            anchors { left: searching.right; right: fresh.visible ? fresh.left : more.left; margins: 6; verticalCenter: parent.verticalCenter }
            Txt {
                objectName: "list-title"
                width: parent.width
                horizontalAlignment: Text.AlignHCenter
                text: page.archive ? T.of("Archived") : "Confluence"
                font.weight: Font.Bold
                font.pixelSize: Theme.fontSize + 2
                wrapMode: Text.NoWrap
                elide: Text.ElideRight
            }
            // Of which network the archived chats are.
            Txt {
                visible: page.archive && text !== ""
                width: parent.width
                horizontalAlignment: Text.AlignHCenter
                text: Chats.tabName
                color: Theme.dim
                font.pixelSize: Theme.small
                wrapMode: Text.NoWrap
                elide: Text.ElideRight
            }
            // How the connections are. The names are cut when there is no
            // room, and never the word that says what is wrong with them.
            Row {
                id: connections
                objectName: "connections"
                readonly property string text: Accounts.troubled ? Accounts.troubled + ": " + Accounts.trouble : Accounts.trouble
                visible: Accounts.trouble !== "" && !page.archive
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
            id: fresh
            objectName: "new-chat"
            anchors { right: more.left; verticalCenter: parent.verticalCenter }
            visible: !page.narrow && NewChat.able
            name: "edit"
            text: T.of("New conversation")
            onClicked: page.wanted("new-chat", "")
        }
        IconButton {
            id: more
            objectName: "main-menu"
            anchors { right: parent.right; rightMargin: 6; verticalCenter: parent.verticalCenter }
            name: "menu"
            text: T.of("Menu")
            onClicked: Ui.menu(more, [
                { text: T.of("Settings"), icon: "settings", run: () => page.wanted("settings", "") },
                { text: T.of("Sticker manager"), icon: "confluence-sticker-symbolic", run: () => page.wanted("stickers", "") },
                { text: T.of("About Confluence"), icon: "info", run: () => page.wanted("about", "") },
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
                // else is sorted out in the list of accounts.
                onClicked: {
                    const locked = Accounts.noticeLocked;
                    if (locked)
                        Ui.unlock(locked);
                    else
                        page.wanted("settings", "accounts");
                }
            }
        }
        Item {
            id: box
            visible: searching.checked
            objectName: "search-box"
            y: banner.height
            width: parent.width
            height: searching.checked ? 56 : 0
            SearchField {
                id: field
                objectName: "search-field"
                anchors { left: parent.left; right: parent.right; margins: 10; verticalCenter: parent.verticalCenter }
                hint: T.of("Search")
                onTextChanged: Chats.query = text
                Keys.onEscapePressed: page.endSearch()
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
        // On a phone, pulling it down brings up the search. It stays where it
        // is, and also one that is not longer than the window can be pulled.
        boundsBehavior: page.narrow ? Flickable.DragOverBounds : Flickable.StopAtBounds
        boundsMovement: Flickable.StopAtBounds
        onVerticalOvershootChanged: {
            if (page.narrow && dragging && verticalOvershoot < -56 && !searching.checked)
                page.search();
        }
        bottomMargin: page.round ? 88 : 6
        reuseItems: true
        Base.ScrollBar.vertical: Bar {}
        move: Transition { NumberAnimation { property: "y"; duration: Motion.normal } }
        displaced: Transition { NumberAnimation { property: "y"; duration: Motion.normal } }
        delegate: ChatRow { width: view.width; measure: page.measure }

        header: Item {
            width: view.width
            height: archived.visible ? archived.height : named.visible ? named.height : 0
            // What is on top stays there when this comes or goes.
            onHeightChanged: if (view.contentY <= view.originY + height + 1 || view.atYBeginning) Qt.callLater(view.positionViewAtBeginning)
            ArchiveRow {
                id: archived
                visible: Chats.archived > 0 && !Chats.archive && !Chats.searching
                width: parent.width
                measure: page.measure
                onClicked: {
                    Chats.archive = true;
                    back.forceActiveFocus();
                }
            }
            Heading {
                id: named
                objectName: "chats-heading"
                visible: Chats.searching && view.count > 0
                text: T.of("Chats")
            }
        }
        // The messages of every account, under the chats.
        footer: Column {
            id: messages
            width: view.width
            visible: Chats.searching
            height: visible ? implicitHeight : 0
            Heading {
                objectName: "messages-heading"
                visible: found.count > 0
                text: T.of("Messages")
            }
            Repeater {
                id: found
                model: Chats.searching ? Everywhere : null
                FoundRow {
                    width: messages.width
                    measure: page.measure
                    onClicked: page.messageWanted(account, chat, message)
                }
            }
            Item {
                visible: Everywhere.looking
                width: parent.width
                height: 64
                Spinner { anchors.centerIn: parent; size: 28 }
            }
        }
        readonly property bool ending: Chats.searching && contentY + height > originY + contentHeight - 300
        onEndingChanged: page.goOn()
        Connections {
            target: Chats
            function onChosen() { view.positionViewAtBeginning(); }
        }
        // A page that is shorter than the window has no end to come near to.
        Connections {
            target: Everywhere
            function onStateChanged() { Qt.callLater(page.goOn); }
        }
    }
    function goOn() {
        if (view.ending && !Everywhere.looking)
            Everywhere.more();
    }
    component Heading: Item {
        property alias text: words.text
        width: view.width
        height: words.height + 18
        Txt { id: words; x: 16; y: 12; width: parent.width - 32; font.weight: Font.DemiBold }
    }

    Placeholders {
        objectName: "placeholders"
        measure: page.measure
        anchors.fill: view
        visible: Chats.state === "loading"
    }

    Column {
        objectName: "not-found"
        visible: view.visible && Chats.searching && view.count === 0 && Everywhere.count === 0 && !Everywhere.looking
        anchors.centerIn: view
        width: Math.min(view.width - 48, 320)
        spacing: 14
        Icon { anchors.horizontalCenter: parent.horizontalCenter; name: "search"; size: 72; color: Theme.dim }
        Txt {
            width: parent.width
            horizontalAlignment: Text.AlignHCenter
            font.pixelSize: Theme.fontSize + 5
            font.weight: Font.Bold
            text: T.of("No results")
        }
    }

    // Over the tabs, where the thumb is.
    IconButton {
        objectName: "round-new"
        visible: page.round
        anchors { right: view.right; bottom: view.bottom; margins: 16 }
        width: 56
        height: 56
        rim: 0
        size: 24
        filled: true
        name: "edit"
        text: T.of("New conversation")
        onClicked: page.wanted("new-chat", "")
    }

    // What there is instead of a list.
    Column {
        id: instead
        objectName: "instead"
        readonly property var about: ({
            "away": { icon: "offline", title: T.of("Confluence is not running"), action: T.of("Try again"), run: () => App.tryAgain() },
            "no-accounts": { icon: "chat", title: T.of("No accounts yet"), words: T.of("Link a Matrix or WhatsApp account to start."),
                action: T.of("Add account"), suggested: true, run: () => page.wanted("add-account", "") },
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
