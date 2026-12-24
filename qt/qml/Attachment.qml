// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
import QtQuick
import Confluence

// What a message carries besides text: a picture, a video, a sticker, sound or
// a file.
Loader {
    id: attachment
    required property var message
    required property var holder

    sourceComponent: message.kind === "sticker" ? sticker : holder.pictured ? tile
        : message.kind === "voice" || message.kind === "audio" ? sound : file

    Component {
        id: sticker
        StickerSpot { message: attachment.message; holder: attachment.holder }
    }
    Component {
        id: tile
        MediaTile { message: attachment.message; holder: attachment.holder; stamped: attachment.holder.stampOnPicture }
    }
    Component {
        id: sound
        VoiceNote { message: attachment.message; holder: attachment.holder }
    }
    Component {
        id: file
        FileRow { message: attachment.message; holder: attachment.holder }
    }
}
