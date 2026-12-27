// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
import QtQuick
import QtQuick.Templates as Base
import Confluence

// Where a message is written, a voice one recorded or a sticker chosen.
Rectangle {
    id: composer
    property int most: 860
    // What the file dialog shows for them.
    readonly property string looks: "*.jpg *.jpeg *.jfif *.png *.gif *.webp *.heic *.heif *.avif *.jxl *.bmp *.svg *.tif *.tiff *.mp4 *.m4v *.mov *.webm *.mkv *.avi *.3gp *.mpg *.mpeg *.ogv"
    readonly property string sounds: "*.mp3 *.ogg *.oga *.opus *.m4a *.aac *.flac *.wav *.wma *.amr *.3ga *.mka *.aiff"
    readonly property bool writing: entry.text.trim() !== ""
    // There is a recording, under way or waiting to be sent or discarded.
    readonly property bool recording: Recorder.look !== ""
    // Whether the button beside the entry records.
    readonly property bool microphone: !recording && !writing && !Chat.editing && !Chat.textOnly
    readonly property bool narrow: Ui.host?.narrow ?? false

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
    // An emoji goes where the entry has its cursor. The keyboard of a phone
    // stays away.
    function put(emoji) {
        entry.remove(entry.selectionStart, entry.selectionEnd);
        entry.insert(entry.cursorPosition, emoji);
    }
    // Begins a recording that goes on by itself.
    function record() {
        // Playback would leak into it.
        Player.pause();
        Recorder.start();
    }
    // It was sent or thrown away: where there are keys, they go on where they
    // were.
    function writeOn() {
        if (!narrow)
            entry.forceActiveFocus();
    }
    readonly property alias panelShown: panel.shown
    // What is looked for in the panel is left before the panel is.
    function leavePanel() {
        if (panel.searched) {
            panel.forget();
            return;
        }
        panel.shown = false;
        // On a phone the entry would bring its keyboard.
        (narrow ? stickers : entry).forceActiveFocus();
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
            composer.put(text);
            entry.forceActiveFocus();
        }
    }
    Connections {
        target: Recorder
        // The entry goes out of sight, and the keyboard of a phone with it.
        function onChanged() {
            if (composer.recording && entry.activeFocus)
                action.forceActiveFocus();
        }
    }
    EnterKey {
        field: entry
        wide: !composer.narrow
        onSent: composer.send()
        // Not from a message that is being answered or changed already.
        onWentUp: if (Chat.bar.who === undefined) Chat.editLast()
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
            width: parent.width
            height: Math.max(action.height, pill.height + 2 * pill.anchors.bottomMargin)

            // The field in one piece with its buttons, and with who is answered
            // over it. A recording takes the place of the text.
            Rectangle {
                id: pill
                objectName: "pill"
                anchors { left: parent.left; right: action.left; rightMargin: 6; bottom: parent.bottom; bottomMargin: 2 }
                height: inside.height
                radius: 22
                color: Theme.card
                border.width: 1
                border.color: entry.activeFocus ? Theme.accent : Theme.line
                Column {
                    id: inside
                    width: parent.width

                    Item {
                        objectName: "bar"
                        readonly property color tone: (Chat.bar.color ?? -1) < 0 ? Theme.readable(Theme.accent, Theme.card) : Theme.senderColor(Chat.bar.color, Theme.card)
                        visible: Chat.bar.who !== undefined
                        width: parent.width
                        height: 48
                        Rectangle { id: line; x: 14; y: 8; width: 3; height: 36; radius: 1.5; color: parent.tone }
                        Image {
                            id: picture
                            objectName: "bar-picture"
                            readonly property string file: Chat.bar.picture ?? ""
                            visible: file !== ""
                            anchors { left: line.right; leftMargin: 8; verticalCenter: line.verticalCenter }
                            width: 36
                            height: 36
                            source: visible ? App.cover(file, Math.round(5 * Screen.devicePixelRatio)) : ""
                            sourceSize: Qt.size(Math.ceil(36 * Screen.devicePixelRatio), Math.ceil(36 * Screen.devicePixelRatio))
                        }
                        Column {
                            anchors { left: picture.visible ? picture.right : line.right; leftMargin: 8; right: forget.left; rightMargin: 4; verticalCenter: line.verticalCenter }
                            Txt { width: parent.width; text: Chat.bar.who ?? ""; color: parent.parent.tone; font.pixelSize: Theme.small; font.weight: Font.DemiBold; wrapMode: Text.NoWrap; elide: Text.ElideRight }
                            Txt { width: parent.width; text: Chat.bar.what ?? ""; font.pixelSize: Theme.small; color: Theme.dim; wrapMode: Text.NoWrap; elide: Text.ElideRight }
                        }
                        IconButton {
                            id: forget
                            objectName: "bar-cancel"
                            anchors { right: parent.right; top: parent.top; topMargin: 4 }
                            name: "close"
                            size: 18
                            text: T.of("Cancel")
                            onClicked: Chat.leaveBar()
                        }
                    }

                    // One goes as the other comes. How high it is changes at
                    // once.
                    Item {
                        width: parent.width
                        height: composer.recording ? recorder.height : field.height
                        Item {
                            // What is only out of sight would keep the keyboard.
                            enabled: !composer.recording
                            opacity: enabled ? 1 : 0
                            visible: opacity > 0
                            Behavior on opacity { NumberAnimation { duration: Motion.quick } }
                            width: parent.width
                            height: field.height
                            IconButton {
                                id: stickers
                                objectName: "stickers"
                                anchors { left: parent.left; bottom: parent.bottom }
                                visible: !Chat.textOnly
                                name: panel.shown ? "keyboard" : "confluence-sticker-symbolic"
                                text: T.of("Stickers")
                                enabled: !Chat.editing
                                onClicked: {
                                    panel.shown = !panel.shown;
                                    // Off the entry, so an on-screen keyboard makes
                                    // room, and back to it.
                                    (panel.shown ? stickers : entry).forceActiveFocus();
                                }
                            }
                            Flickable {
                                id: field
                                anchors { left: stickers.visible ? stickers.right : parent.left; leftMargin: stickers.visible ? 0 : 12; right: attach.visible ? attach.left : parent.right; rightMargin: attach.visible ? 0 : 12; bottom: parent.bottom }
                                height: Math.min(160, Math.max(44, entry.implicitHeight))
                                clip: true
                                boundsBehavior: Flickable.StopAtBounds
                                Base.ScrollBar.vertical: Bar {}
                                Base.TextArea.flickable: Base.TextArea {
                                    id: entry
                                    objectName: "entry"
                                    implicitHeight: contentHeight + topPadding + bottomPadding
                                    leftPadding: 4
                                    rightPadding: 8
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
                                    Keys.onPressed: event => {
                                        if (event.matches(StandardKey.Paste)) {
                                            composer.paste();
                                            event.accepted = true;
                                        }
                                    }
                                    FontMetrics { id: metrics; font: entry.font }
                                    Txt {
                                        x: entry.leftPadding
                                        y: entry.topPadding
                                        width: entry.width - x - entry.rightPadding
                                        visible: entry.length === 0 && !entry.preeditText
                                        text: T.of("Message")
                                        color: Theme.dim
                                        wrapMode: Text.NoWrap
                                        elide: Text.ElideRight
                                    }
                                }
                            }
                            IconButton {
                                id: attach
                                objectName: "attach"
                                anchors { right: parent.right; bottom: parent.bottom }
                                // On a small phone the text gets its room.
                                visible: !Chat.textOnly && (entry.length === 0 || composer.width >= 380)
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
                        }

                        RecordRow {
                            id: recorder
                            enabled: composer.recording
                            opacity: enabled ? 1 : 0
                            visible: opacity > 0
                            Behavior on opacity { NumberAnimation { duration: Motion.quick } }
                            width: parent.width
                            onDiscarded: {
                                Recorder.discard();
                                composer.writeOn();
                            }
                        }
                    }
                }
            }

            // It stays where it is whatever is beside it: a finger may be on it.
            IconButton {
                id: action
                objectName: "send"
                readonly property bool held: Recorder.look === "held"
                anchors { right: parent.right; bottom: parent.bottom }
                width: 48
                height: 48
                // Larger while it is held, and it takes no more room.
                rim: held ? -4 : 0
                filled: true
                name: composer.microphone || held ? "mic" : Chat.editing && !composer.recording ? "check" : "send"
                text: held ? "" : composer.recording ? T.of("Send recording") : Chat.editing || Chat.textOnly || composer.writing ? T.of("Send") : T.of("Record a voice message")
                // The text of a message cannot become nothing: that is what
                // deleting it is for.
                enabled: composer.recording || !(Chat.editing || Chat.textOnly) || composer.writing
                onClicked: {
                    if (composer.recording) {
                        Recorder.send();
                        composer.writeOn();
                    } else if (composer.microphone) {
                        composer.record();
                    } else {
                        composer.send();
                    }
                }
            }
            // The microphone is held while somebody speaks. It may move under the
            // finger, when the keyboard of a phone goes.
            MouseArea {
                id: finger
                property point from
                function at(event): point { return mapToItem(null, event.x, event.y); }
                anchors.fill: action
                enabled: composer.microphone || action.held
                preventStealing: true
                onPressed: event => {
                    from = at(event);
                    Player.pause();
                    Recorder.press();
                }
                onPositionChanged: event => {
                    const now = at(event);
                    Recorder.moves(now.x - from.x, now.y - from.y);
                }
                onReleased: {
                    Recorder.release();
                    if (!composer.recording)
                        composer.writeOn();
                }
                onCanceled: Recorder.lose()
            }
            // Over the button that is held: its lock is in the same line.
            Rectangle {
                objectName: "record-lock"
                readonly property bool there: action.held && Recorder.lasts
                anchors { right: parent.right; bottom: action.top; bottomMargin: 12 }
                width: hint.width + sign.width + 14 + 6 + 14
                height: 36
                radius: 18
                color: Theme.card
                border.width: 1
                border.color: Theme.line
                opacity: there ? 1 : 0
                visible: opacity > 0
                Behavior on opacity { NumberAnimation { duration: Motion.quick } }
                Txt { id: hint; x: 14; anchors.verticalCenter: parent.verticalCenter; text: T.of("Slide up to lock"); font.pixelSize: Theme.small; wrapMode: Text.NoWrap }
                Icon { id: sign; anchors { right: parent.right; rightMargin: 14; verticalCenter: parent.verticalCenter } name: "lock"; size: 20 }
            }
        }

        StickerPanel {
            id: panel
            width: parent.width
            onEmoji: emoji => composer.put(emoji)
        }
    }
}
