// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
import QtQuick
import QtQuick.Templates as Base
import Confluence

// Files before they are sent: what they are, how they leave and some words.
// Closing it sends nothing.
AppDialog {
    id: dialog
    title: Outgoing.name
    wide: 440
    tall: 600
    foot: ends.height
    // What was not taken can be offered again while this one is still going:
    // only what is on show now is what the user does not send.
    onAboutToHide: Outgoing.drop()
    onAboutToShow: {
        words.text = Outgoing.words;
        words.cursorPosition = words.length;
    }
    // On a phone the keyboard would cover what there is to look at.
    onOpened: if (!narrow) words.forceActiveFocus()

    Connections {
        target: Outgoing
        function onChanged() {
            if (Outgoing.count === 0)
                dialog.close();
        }
    }
    function send() {
        Outgoing.words = words.text;
        Outgoing.send();
    }

    Item {
        id: many
        width: parent.width
        height: Outgoing.count > 1 ? said.height + 6 : 0
        Txt {
            id: said
            objectName: "send-count"
            visible: Outgoing.count > 1
            width: parent.width
            text: T.count("1 file", "{} files", Outgoing.count)
            color: Theme.dim
            font.pixelSize: Theme.small
            horizontalAlignment: Text.AlignHCenter
        }
    }
    ListView {
        id: list
        objectName: "send-files"
        anchors { top: many.bottom; bottom: ends.top; horizontalCenter: parent.horizontalCenter }
        width: Math.min(parent.width - 24, 520)
        clip: true
        spacing: 8
        boundsBehavior: Flickable.StopAtBounds
        model: Outgoing
        Base.ScrollBar.vertical: Bar {}
        delegate: Rectangle {
            id: card
            required property int index
            required property string path
            required property string name
            required property string size
            required property string kind
            required property string icon
            // One picture on its own is shown large.
            readonly property bool large: ListView.view.count === 1 && kind === "image" && photo.status !== Image.Error
            objectName: "send-card"
            width: ListView.view.width
            height: large ? Math.max(120, ListView.view.height) : 64
            radius: 12
            color: large ? "transparent" : Theme.card
            Image {
                id: photo
                visible: card.kind === "image" && status !== Image.Error
                x: card.large ? 0 : 8
                y: card.large ? 0 : 8
                width: card.large ? card.width : 48
                height: card.large ? card.height : 48
                source: card.kind === "image" ? (card.large ? App.picture(card.path, 0) : App.cover(card.path, Math.round(8 * Screen.devicePixelRatio))) : ""
                sourceSize: Qt.size(Math.ceil(width * Screen.devicePixelRatio), Math.ceil(height * Screen.devicePixelRatio))
                fillMode: card.large ? Image.PreserveAspectFit : Image.Stretch
                Accessible.role: Accessible.Graphic
                Accessible.name: card.name
            }
            Rectangle {
                visible: !photo.visible
                x: 8
                y: 8
                width: 48
                height: 48
                radius: 8
                color: Qt.alpha(Theme.accent, 0.18)
                Icon { anchors.centerIn: parent; name: card.icon; size: 24; color: Theme.accentText }
            }
            Column {
                visible: !card.large
                anchors { left: parent.left; leftMargin: 68; right: out.visible ? out.left : parent.right; rightMargin: 8; verticalCenter: parent.verticalCenter }
                spacing: 2
                Txt { width: parent.width; text: card.name; wrapMode: Text.NoWrap; elide: Text.ElideMiddle }
                Txt { visible: text !== ""; width: parent.width; text: card.size; color: Theme.dim; font.pixelSize: Theme.small; wrapMode: Text.NoWrap }
            }
            IconButton {
                id: out
                objectName: "send-remove"
                visible: Outgoing.count > 1
                anchors { right: parent.right; rightMargin: 6; verticalCenter: parent.verticalCenter }
                name: "close"
                size: 18
                text: T.of("Remove")
                onClicked: Outgoing.removeAt(card.index)
            }
        }
    }
    Column {
        id: ends
        anchors { bottom: parent.bottom; horizontalCenter: parent.horizontalCenter }
        width: Math.min(parent.width - 24, 520)
        topPadding: 10
        bottomPadding: 12
        spacing: 10
        Group {
            visible: Outgoing.looks || Outgoing.sounds
            ActionRow {
                objectName: "send-as-file"
                visible: Outgoing.looks
                title: T.of("Send as a file")
                tappable: true
                last: !Outgoing.sounds
                onClicked: Outgoing.asFile = !Outgoing.asFile
                Toggle { on: Outgoing.asFile; onClicked: Outgoing.asFile = !Outgoing.asFile }
            }
            ActionRow {
                objectName: "send-as-voice"
                visible: Outgoing.sounds
                title: T.of("Send as a voice message")
                // The one switch that is there and cannot be used: what is
                // missing can be installed.
                subtitle: Outgoing.voiceAllowed ? "" : T.of("Needs ffmpeg or gstreamer1.0-tools")
                tappable: true
                enabled: Outgoing.voiceAllowed
                opacity: enabled ? 1 : 0.6
                last: true
                onClicked: Outgoing.asVoice = !Outgoing.asVoice
                Toggle { on: Outgoing.asVoice; onClicked: Outgoing.asVoice = !Outgoing.asVoice }
            }
        }
        Item {
            width: parent.width
            height: Math.max(44, field.height)
            Rectangle {
                id: field
                anchors { left: parent.left; right: go.left; rightMargin: 8; bottom: parent.bottom }
                height: Math.min(116, Math.max(44, words.implicitHeight))
                radius: 20
                color: Theme.card
                border.width: 1
                border.color: words.activeFocus ? Theme.accent : Theme.line
                Flickable {
                    anchors.fill: parent
                    clip: true
                    boundsBehavior: Flickable.StopAtBounds
                    Base.ScrollBar.vertical: Bar {}
                    Base.TextArea.flickable: Base.TextArea {
                        id: words
                        objectName: "send-words"
                        implicitHeight: contentHeight + topPadding + bottomPadding
                        leftPadding: 16
                        rightPadding: 16
                        topPadding: Math.round((44 - metrics.height) / 2)
                        bottomPadding: topPadding
                        color: Theme.text
                        selectionColor: Theme.accent
                        selectedTextColor: Theme.onAccent
                        font.pixelSize: Theme.fontSize
                        textFormat: TextEdit.PlainText
                        wrapMode: TextEdit.Wrap
                        selectByMouse: true
                        Accessible.name: T.of("Add a caption…")
                        // Kept as it is written: it comes back with the files
                        // that are not taken.
                        onTextChanged: if (dialog.visible) Outgoing.words = text
                        onPressAndHold: event => edit.openAt(Qt.point(event.x, event.y))
                        EditMenu { id: edit; editor: words }
                        Keys.onPressed: event => {
                            if ((event.key === Qt.Key_Return || event.key === Qt.Key_Enter) && !(event.modifiers & Qt.ShiftModifier)) {
                                dialog.send();
                                event.accepted = true;
                            }
                        }
                        FontMetrics { id: metrics; font: words.font }
                        Txt {
                            x: 16
                            y: words.topPadding
                            visible: words.length === 0 && !words.preeditText
                            text: T.of("Add a caption…")
                            color: Theme.dim
                        }
                    }
                }
            }
            IconButton {
                id: go
                objectName: "send-files-go"
                anchors { right: parent.right; bottom: parent.bottom }
                filled: true
                name: "send"
                text: T.of("Send")
                onClicked: dialog.send()
            }
        }
    }
}
