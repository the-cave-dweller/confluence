// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
import QtQuick
import Confluence

// Where the page about the chat on screen is: beside the conversation on a very
// wide window, which is this, a dialog over it on a desktop, and in the place of
// its messages on a phone.
Rectangle {
    id: aside
    required property ChatPage conversation
    // Where it goes on a window like this one: `pane`, `dialog` or `page`. And
    // where it is now, if it is open.
    property string kind: "dialog"
    property string where
    // The user has it beside the conversation: it stays there for the next ones,
    // and comes back when there is room for it again.
    property bool beside: false
    signal addWanted()

    // The header was tapped. Beside the conversation that closes the page too.
    function turn() {
        if (where === "") {
            open();
        } else if (where === "pane") {
            beside = false;
            leave();
        }
    }
    function open() {
        if (!ChatInfo.offered)
            return;
        ChatInfo.open();
        ChatInfo.ask();
        put(kind);
    }
    function put(goes) {
        where = goes;
        if (goes === "pane")
            beside = true;
        else if (goes === "page")
            conversation.cover("details");
        else
            dialog.open();
    }
    function leave() {
        const was = where;
        where = "";
        ChatInfo.close();
        if (was === "page")
            conversation.uncover();
        else if (was === "dialog")
            dialog.close();
    }
    // The same, where it covers the conversation.
    function uncover() {
        if (where === "dialog" || where === "page")
            leave();
    }
    // Another chat is open, or none: what is beside it is about that one.
    function renew() {
        uncover();
        if (beside && kind === "pane" && ChatInfo.offered) {
            stale = true;
            ChatInfo.open();
            where = "pane";
            stale = false;
        } else {
            leave();
        }
    }
    // The page is made anew.
    property bool stale: false

    // The window is wider now, or narrower.
    onKindChanged: {
        if (where === kind)
            return;
        if (where === "") {
            if (beside && kind === "pane")
                open();
        } else if (where === "pane") {
            // Nothing covers the conversation by itself.
            leave();
        } else if (where === "dialog") {
            put(kind);
            dialog.close();
        } else {
            // What was opened from it stays over the conversation.
            const covered = conversation.over === "media";
            conversation.under = "";
            if (covered && kind !== "pane") {
                where = "";
                ChatInfo.close();
                return;
            }
            put(kind);
            if (!covered)
                conversation.uncover();
        }
    }
    Connections {
        target: aside.conversation
        function onAboutWanted() { aside.turn(); }
        // It went back to its messages, or to a search in them.
        function onOverChanged() {
            if (aside.where === "page" && !["details", "media"].includes(aside.conversation.over)) {
                aside.where = "";
                ChatInfo.close();
            }
        }
    }
    // Its messages are wanted, from outside.
    Connections {
        target: App
        function onChatWanted() { aside.uncover(); }
    }
    Connections {
        target: Chat
        function onOpened() { aside.renew(); }
        function onClosed() { aside.renew(); }
        function onLeft() { aside.leave(); }
        // A message is to be shown.
        function onHuntingChanged() { if (Chat.hunting) aside.uncover(); }
    }

    objectName: "aside"
    visible: where === "pane"
    width: where === "pane" ? 361 : 0
    color: Theme.window
    Rectangle { width: 1; height: parent.height; color: Theme.line; z: 1 }
    Item {
        id: header
        x: 1
        width: parent.width - 1
        height: 56
        Txt {
            anchors.centerIn: parent
            width: Math.min(implicitWidth, parent.width - 112)
            text: T.of("Details")
            font.weight: Font.DemiBold
            wrapMode: Text.NoWrap
            elide: Text.ElideRight
        }
        IconButton {
            objectName: "aside-close"
            anchors { right: parent.right; rightMargin: 4; verticalCenter: parent.verticalCenter }
            name: "close"
            text: T.of("Close")
            onClicked: aside.turn()
        }
        Rectangle { anchors.bottom: parent.bottom; width: parent.width; height: 1; color: Theme.line }
    }
    Item {
        id: beneath
        anchors { top: header.bottom; left: header.left; right: header.right; bottom: parent.bottom }
    }

    AppDialog {
        id: dialog
        objectName: "details-dialog"
        title: T.of("Details")
        wide: 480
        tall: 680
        onAboutToHide: {
            if (aside.where !== "dialog")
                return;
            aside.where = "";
            ChatInfo.close();
        }
        // It gives the keyboard back once it is gone, and the search takes it.
        property bool searches: false
        onAboutToShow: searches = false
        onClosed: {
            if (searches)
                aside.conversation.search();
        }
        Item { id: inside; anchors.fill: parent }
    }

    // One page for all of them: what is being written in it goes along.
    Loader {
        parent: aside.where === "pane" ? beneath : aside.where === "page" ? aside.conversation.place : inside
        anchors.fill: parent
        active: (aside.where !== "" || dialog.visible) && !aside.stale
        sourceComponent: DetailsPage {
            // On a phone they go over the page, and back to it.
            onMediaWanted: {
                if (aside.where === "dialog")
                    aside.leave();
                aside.conversation.cover("media");
            }
            onSearchWanted: {
                dialog.searches = aside.where === "dialog";
                aside.uncover();
                if (!dialog.searches)
                    aside.conversation.search();
            }
            onAddWanted: aside.addWanted()
        }
    }
}
