// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
import QtQuick
import QtQuick.Templates as Base
import Confluence

// What a message carries besides text: a picture, a sticker, sound or a file.
Column {
    id: attachment
    required property var message
    required property var holder
    readonly property bool here: message.fetchText === ""
    readonly property bool sound: message.kind === "voice" || message.kind === "audio"
    readonly property bool picture: message.path !== "" && message.pictureWidth > 0 && (!here || message.kind === "image" || message.kind === "sticker")

    spacing: 4

    Loader {
        active: attachment.picture
        visible: active
        sourceComponent: Item {
            readonly property real limit: Math.min(attachment.holder.inside, attachment.message.kind === "sticker" ? 130 : 260)
            readonly property real zoom: Math.min(1, limit / attachment.message.pictureWidth, limit / attachment.message.pictureHeight)
            width: Math.max(24, Math.round(attachment.message.pictureWidth * zoom))
            height: Math.max(24, Math.round(attachment.message.pictureHeight * zoom))
            Loader {
                anchors.fill: parent
                sourceComponent: attachment.message.animated ? moving : still
            }
            Component {
                id: still
                Image {
                    source: App.picture(attachment.message.path, attachment.message.kind === "sticker" ? 0 : Math.round(10 * Screen.devicePixelRatio))
                    sourceSize: Qt.size(Math.ceil(width * Screen.devicePixelRatio), Math.ceil(height * Screen.devicePixelRatio))
                    fillMode: Image.PreserveAspectFit
                }
            }
            Component {
                id: moving
                AnimatedImage {
                    source: App.fileUrl(attachment.message.path)
                    cache: false
                    playing: App.visible
                    fillMode: Image.PreserveAspectFit
                    smooth: true
                    mipmap: true
                }
            }
            TapHandler {
                enabled: attachment.here
                onTapped: App.openFile(attachment.message.path)
            }
        }
    }
    Txt {
        visible: attachment.here && !attachment.picture && (attachment.message.kind === "image" || attachment.message.kind === "sticker")
        text: attachment.message.file
        color: attachment.holder.dim
        font.pixelSize: attachment.holder.px
    }
    Loader {
        active: attachment.here && attachment.sound
        visible: active
        sourceComponent: VoiceNote {
            path: attachment.message.path
            samples: attachment.message.waveform
            total: attachment.message.length
            ink: attachment.holder.ink
        }
    }
    Loader {
        active: !attachment.here || attachment.message.kind === "video" || attachment.message.kind === "file"
        visible: active
        sourceComponent: Base.AbstractButton {
            id: button
            objectName: "file-button"
            readonly property bool small: attachment.message.kind === "video"
            width: Math.min(attachment.holder.inside, 52 + label.implicitWidth)
            height: 44
            enabled: !attachment.message.fetching
            opacity: enabled ? 1 : 0.5
            Accessible.name: label.text
            background: Rectangle {
                radius: 10
                color: Qt.alpha(attachment.holder.ink, button.pressed ? 0.2 : button.hovered ? 0.14 : 0.08)
            }
            contentItem: Item {
                Icon {
                    x: 10
                    anchors.verticalCenter: parent.verticalCenter
                    name: !attachment.here ? "download" : button.small ? "camera" : "file"
                    size: 20
                    color: attachment.holder.ink
                }
                Txt {
                    id: label
                    anchors { left: parent.left; leftMargin: 38; right: parent.right; rightMargin: 12; verticalCenter: parent.verticalCenter }
                    text: attachment.here ? attachment.message.file : attachment.message.fetchText
                    color: attachment.holder.ink
                    wrapMode: Text.NoWrap
                    elide: Text.ElideMiddle
                }
            }
            onClicked: attachment.here ? App.openFile(attachment.message.path) : Chat.fetch(attachment.message.message)
        }
    }
}
