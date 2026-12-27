// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
import QtQuick
import Confluence

// How far a message of the user got: beside it, and in the list of chats. One
// that was read is told from one that only arrived by its colour.
Icon {
    id: mark
    // Nothing without one.
    property string status
    property color arrived: Theme.dim
    property color read: Theme.accentText
    property color failed: Theme.error
    // Whether another one comes in from nothing. In a row that is used again it
    // is that of another message.
    property bool fades: false
    property string before
    Component.onCompleted: before = status
    onStatusChanged: {
        if (fades && before !== "" && status !== "")
            fade.run();
        before = status;
    }
    Fade { id: fade; target: mark; to: mark.color.a }
    readonly property var signs: ({ pending: "clock", sent: "check", delivered: "checks", read: "checks", failed: "warning" })
    // What it says to who does not see it.
    readonly property string says: {
        switch (status) {
        case "pending":
            return T.of("Sending");
        case "sent":
            return T.of("Sent");
        case "delivered":
            return T.of("Delivered");
        case "read":
            return T.of("Read");
        case "failed":
            return T.of("Not sent");
        }
        return "";
    }

    visible: says !== ""
    name: signs[status] ?? ""
    size: 14
    color: status === "failed" ? failed : status === "read" ? read : arrived
    Accessible.role: Accessible.Graphic
    Accessible.name: says
}
