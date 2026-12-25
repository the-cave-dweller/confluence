// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
import QtQuick
import Confluence

// When a message was sent and how far it got.
Row {
    id: stamp
    required property var message
    property int px: Theme.small
    property color dim: Theme.dim
    // Of what stands out: a message that was read, and one that was not sent.
    property color accent: Theme.accentText
    property color failed: Theme.error

    spacing: 5
    Txt {
        text: (stamp.message.edited && stamp.message.kind !== "deleted" ? T.of("edited") + " · " : "") + stamp.message.time
        color: stamp.dim
        font.pixelSize: stamp.px
        wrapMode: Text.NoWrap
    }
    // The user's own voice: it lights up once the other side has listened.
    Icon {
        objectName: "heard"
        visible: stamp.message.outgoing && stamp.message.kind === "voice"
        anchors.verticalCenter: parent.verticalCenter
        name: "mic"
        size: 14
        color: stamp.message.played ? stamp.accent : stamp.dim
    }
    // What waits to be sent says so under it.
    Delivery {
        status: stamp.message.status ?? ""
        dim: stamp.dim
        accent: stamp.accent
        failed: stamp.failed
        font.pixelSize: stamp.px
    }
}
