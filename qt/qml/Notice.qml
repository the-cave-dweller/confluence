// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
import QtQuick
import Confluence

// What is wrong with the accounts, or with the daemon, and the button that
// leads to it.
Rectangle {
    id: banner
    // The page below says it, or it is still early to say so.
    readonly property bool shown: Accounts.notice !== "" && !(Accounts.unreachable && (Chats.state === "loading" || Chats.state === "away"))
    // The accounts are to be shown.
    signal accountsWanted()

    objectName: "notice"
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
        // A locked account goes straight to its recovery key; anything else is
        // sorted out in the list of accounts.
        onClicked: {
            const locked = Accounts.noticeLocked;
            if (locked) {
                Ui.unlock(locked);
            } else {
                // The accounts say it from here on.
                Accounts.relinkSeen();
                banner.accountsWanted();
            }
        }
    }
}
