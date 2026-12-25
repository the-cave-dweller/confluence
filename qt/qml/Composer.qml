// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
import QtQuick
import QtQuick.Templates as Base
import Confluence

// Where a message is written, a voice one recorded or a sticker chosen.
Rectangle {
    id: composer
    property int most: 760
    // What the file dialog shows for them.
    readonly property string looks: "*.jpg *.jpeg *.jfif *.png *.gif *.webp *.heic *.heif *.avif *.jxl *.bmp *.svg *.tif *.tiff *.mp4 *.m4v *.mov *.webm *.mkv *.avi *.3gp *.mpg *.mpeg *.ogv"
    readonly property string sounds: "*.mp3 *.ogg *.oga *.opus *.m4a *.aac *.flac *.wav *.wma *.amr *.3ga *.mka *.aiff"
    readonly property bool writing: entry.text.trim() !== ""
    // Recording, or with a recording that waits to be sent or discarded.
    readonly property bool recording: Recorder.active || Recorder.held

    color: Theme.window
    implicitHeight: column.height + 12

    function send() {
        if (!writing || !Chat.writes)
            return;
        // Emptied first: a text that cannot be sent may be back at once.
        const body = entry.text;
        entry.clear();
        Chat.sendText(body);
    }
    // Set while the program itself puts text in the entry: nobody is typing.
    property bool filling: false
    function fill(text) {
        filling = true;
        entry.text = text;
        entry.cursorPosition = entry.length;
        filling = false;
    }
    function change() {
        composer.fill(Chat.draft);
        panel.shown = false;
    }
    // Something else takes the place of the conversation: nothing on screen
    // would say that the microphone is open.
    function rest() {
        panel.shown = false;
        Recorder.keep();
    }
    // Files and pictures of the clipboard are looked at before they are sent;
    // a text goes where the entry has its cursor.
    function paste() {
        if (!Outgoing.paste())
            entry.paste();
    }
    function attachFrom(filters, title, asFiles) {
        // Another chat may be on screen by the time they are chosen.
        const to = Outgoing.here();
        Ui.files("several", { filters: filters, title: title }, files => Outgoing.offer(to, files, asFiles));
    }
    Connections {
        target: Chat
        function onOpened() { composer.change(); }
        function onClosed() { composer.change(); }
        function onReplying() { entry.forceActiveFocus(); }
        function onReturned() { composer.fill(Chat.restored(entry.text)); }
        function onRewritten(text) { composer.fill(text); }
    }
    Connections {
        target: Outgoing
        // A text was dropped on the conversation.
        function onWritten(text) {
            entry.remove(entry.selectionStart, entry.selectionEnd);
            entry.insert(entry.cursorPosition, text);
            entry.forceActiveFocus();
        }
    }
    // Wherever the keyboard is in the conversation.
    Shortcut {
        sequences: [StandardKey.Paste]
        enabled: composer.enabled && composer.visible && App.chatShown && Ui.covers.length === 0 && !entry.activeFocus && !Ui.host.typesElsewhere
        onActivated: composer.paste()
    }

    Rectangle { width: parent.width; height: 1; color: Theme.line }
    // Taps between the buttons are not for the messages.
    MouseArea { anchors.fill: parent }

    Column {
        id: column
        x: Math.round((parent.width - width) / 2)
        y: 6
        width: Math.min(parent.width - 12, composer.most)
        spacing: 6

        Item {
            objectName: "bar"
            visible: Chat.bar.who !== undefined
            width: parent.width
            height: 46
            Rectangle { x: 4; width: 3; height: parent.height; radius: 1.5; color: Theme.accentText }
            Column {
                anchors { left: parent.left; leftMargin: 16; right: forget.left; rightMargin: 6; verticalCenter: parent.verticalCenter }
                Txt { width: parent.width; text: Chat.bar.who ?? ""; font.pixelSize: Theme.small; font.weight: Font.DemiBold; wrapMode: Text.NoWrap; elide: Text.ElideRight }
                Txt { width: parent.width; text: Chat.bar.what ?? ""; font.pixelSize: Theme.small; color: Theme.dim; wrapMode: Text.NoWrap; elide: Text.ElideRight }
            }
            IconButton {
                id: forget
                objectName: "bar-cancel"
                anchors { right: parent.right; verticalCenter: parent.verticalCenter }
                name: "close"
                size: 18
                text: T.of("Cancel")
                onClicked: Chat.leaveBar()
            }
        }

        Item {
            visible: !composer.recording
            width: parent.width
            height: Math.max(44, field.height)
            IconButton {
                id: attach
                objectName: "attach"
                anchors.bottom: parent.bottom
                name: "attach"
                text: T.of("Attach a file")
                // A text that is being changed takes none.
                enabled: !Chat.editing
                onClicked: Ui.menu(attach, [
                    { text: T.of("Photos and videos"), icon: "pictures", run: () => composer.attachFrom([T.of("Photos and videos") + " (" + composer.looks + ")"], T.of("Photos and videos"), false) },
                    { text: T.of("File"), icon: "file", run: () => composer.attachFrom([], T.of("File"), true) },
                    { text: T.of("Audio"), icon: "music", run: () => composer.attachFrom([T.of("Audio") + " (" + composer.sounds + ")"], T.of("Audio"), false) },
                ], undefined, { sheet: true })
            }
            IconButton {
                id: stickers
                objectName: "stickers"
                anchors { left: attach.right; bottom: parent.bottom }
                name: "confluence-sticker-symbolic"
                text: T.of("Stickers")
                checked: panel.shown
                enabled: !Chat.editing
                onClicked: {
                    panel.shown = !panel.shown;
                    // Off the entry, so an on-screen keyboard makes room.
                    if (panel.shown)
                        stickers.forceActiveFocus();
                }
            }
            Rectangle {
                id: field
                anchors { left: stickers.right; leftMargin: 4; right: action.left; rightMargin: 4; bottom: parent.bottom }
                height: Math.min(148, Math.max(44, entry.implicitHeight))
                radius: 20
                color: Theme.card
                border.width: 1
                border.color: entry.activeFocus ? Theme.accent : Theme.line
                Flickable {
                    id: scroll
                    anchors.fill: parent
                    clip: true
                    boundsBehavior: Flickable.StopAtBounds
                    Base.ScrollBar.vertical: Bar {}
                    Base.TextArea.flickable: Base.TextArea {
                        id: entry
                        objectName: "entry"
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
                        Accessible.name: T.of("Message")
                        onTextChanged: {
                            Chat.draft = text;
                            const some = text.trim() !== "";
                            if (!some || !composer.filling)
                                Chat.writing(some);
                        }
                        onPressAndHold: event => edit.openAt(Qt.point(event.x, event.y))
                        EditMenu { id: edit; editor: entry; pasting: composer.paste }
                        // Shift and Enter keep their meaning of a new line.
                        Keys.onPressed: event => {
                            if ((event.key === Qt.Key_Return || event.key === Qt.Key_Enter) && !(event.modifiers & Qt.ShiftModifier)) {
                                composer.send();
                                event.accepted = true;
                            } else if (event.matches(StandardKey.Paste)) {
                                composer.paste();
                                event.accepted = true;
                            }
                        }
                        FontMetrics { id: metrics; font: entry.font }
                        Txt {
                            x: 16
                            y: entry.topPadding
                            visible: entry.length === 0 && !entry.preeditText
                            text: T.of("Message")
                            color: Theme.dim
                        }
                    }
                }
            }
            IconButton {
                id: action
                objectName: "send"
                anchors { right: parent.right; bottom: parent.bottom }
                filled: true
                name: Chat.editing ? "check" : composer.writing ? "send" : "mic"
                text: Chat.editing || composer.writing ? T.of("Send") : T.of("Record a voice message")
                // The text of a message cannot become nothing: that is what
                // deleting it is for.
                enabled: !Chat.editing || composer.writing
                onClicked: {
                    if (composer.writing) {
                        composer.send();
                    } else {
                        // Playback would leak into the recording.
                        Player.pause();
                        Recorder.start();
                    }
                }
            }
        }

        Item {
            visible: composer.recording
            width: parent.width
            height: 44
            IconButton {
                id: discard
                objectName: "record-discard"
                name: "trash"
                text: T.of("Discard recording")
                onClicked: Recorder.discard()
            }
            // The dot tells of a microphone that is open.
            Rectangle { id: dot; visible: Recorder.active; anchors { left: discard.right; leftMargin: 6; verticalCenter: parent.verticalCenter } width: 12; height: 12; radius: 6; color: "#e01b24" }
            Txt {
                id: lasted
                objectName: "record-time"
                anchors { left: dot.visible ? dot.right : discard.right; leftMargin: 8; verticalCenter: parent.verticalCenter }
                text: App.clock(Recorder.elapsed)
                wrapMode: Text.NoWrap
            }
            Rectangle {
                anchors { left: lasted.right; leftMargin: 12; right: finish.left; rightMargin: 12; verticalCenter: parent.verticalCenter }
                height: 8
                radius: 4
                color: Theme.press
                Rectangle { height: parent.height; radius: 4; color: Theme.accent; width: parent.width * Recorder.level / 100 }
            }
            IconButton {
                id: finish
                objectName: "record-send"
                anchors.right: parent.right
                filled: true
                name: "send"
                text: T.of("Send recording")
                onClicked: Recorder.send()
            }
        }

        StickerPanel {
            id: panel
            width: parent.width
        }
    }
}
