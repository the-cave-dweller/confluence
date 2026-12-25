// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
import QtQuick
import Confluence

// What a message carries besides text: a picture, a video, a sticker, sound or
// a file, or several of them.
Loader {
    id: attachment
    required property var message
    required property var holder
    // The width it asks for, where it has more.
    readonly property real wanted: item?.wanted ?? item?.width ?? 0

    sourceComponent: holder.album ? album : message.kind === "sticker" ? sticker : holder.pictured ? tile
        : message.kind === "voice" || message.kind === "audio" ? sound : file

    Component {
        id: album
        AlbumParts { holder: attachment.holder }
    }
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
        FileRow { message: attachment.message; holder: attachment.holder; stamped: attachment.holder.stampInRow ? attachment.message : null }
    }
}
