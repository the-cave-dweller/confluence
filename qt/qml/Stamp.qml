// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
import QtQuick
import Confluence

// When a message was sent and how far it got. Of those that one person sent in a
// row the last one has the time, unless the user wants it on all of them.
Row {
    id: stamp
    required property var message
    property int px: Theme.small
    property color dim: Theme.dim
    // Of the signs: a message that only arrived, one that was read, and one that
    // was not sent.
    property color arrived: Theme.dim
    property color read: Theme.accentText
    property color failed: Theme.error
    // What there is to say: that it was edited, or heard, is told of any message.
    // On the page of shared media each stands alone.
    readonly property bool timed: message.timed ?? true
    readonly property bool signed: (message.status ?? "") !== "" && (timed || (message.odd ?? false))
    readonly property bool voiced: message.outgoing && message.kind === "voice"
    readonly property bool edited: message.edited && message.kind !== "deleted"
    readonly property bool says: timed || signed || voiced || edited
    readonly property int sign: Math.max(14, Math.round(px * 1.1))

    spacing: 4
    Txt {
        objectName: "stamp-text"
        anchors.verticalCenter: parent.verticalCenter
        visible: text !== ""
        text: (stamp.edited ? T.of("edited") + (stamp.timed ? " · " : stamp.signed || stamp.voiced ? " ·" : "") : "") + (stamp.timed ? stamp.message.time : "")
        color: stamp.dim
        font.pixelSize: stamp.px
        wrapMode: Text.NoWrap
    }
    // The user's own voice: it lights up once the other side has listened.
    Icon {
        objectName: "heard"
        visible: stamp.voiced
        anchors.verticalCenter: parent.verticalCenter
        name: "mic"
        size: stamp.sign
        color: stamp.message.played ? stamp.read : stamp.arrived
    }
    // What waits to be sent says so under it.
    Delivery {
        objectName: "delivery"
        status: stamp.signed ? stamp.message.status : ""
        fades: true
        anchors.verticalCenter: parent.verticalCenter
        size: stamp.sign
        arrived: stamp.arrived
        read: stamp.read
        failed: stamp.failed
    }
}
