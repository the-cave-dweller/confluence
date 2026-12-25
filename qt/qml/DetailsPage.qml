// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
import QtQuick
import Confluence

// The page about the chat on screen: who it is or who is in it, what can be set
// for it, and at its end what loses something.
Scroller {
    id: page
    readonly property var there: ChatInfo.sections
    signal mediaWanted()
    signal searchWanted()
    signal addWanted()
    function has(section) { return there.includes(section); }
    // What is done with a member, after a question where they lose something.
    function act(account, chat, member, name) {
        const question = ChatInfo.questionOf(member, name), run = () => ChatInfo.run(account, chat, member, name);
        if (question.title)
            Ui.warn(question, run);
        else
            run();
    }
    function menuOf(row, at) {
        const account = Chat.account, chat = Chat.chat, member = row.member;
        const entries = ChatInfo.actsOf(member).map(one => ({ text: one.text, icon: one.icon, danger: one.danger, run: () => page.act(account, chat, member, one.name) }));
        if (entries.length > 0)
            Ui.menu(row, entries, at, { sheet: true });
    }

    objectName: "details-page"
    most: 480
    spacing: 18
    // What the keys go to is in sight.
    readonly property Item held: Window.activeFocusItem
    onHeldChanged: reveal()
    onHeightChanged: reveal()
    function reveal() {
        // What the pointer went to is, and does not move under it.
        if (!held || held.visualFocus === false)
            return;
        for (let up = held; up; up = up.parent) {
            if (up !== contentItem)
                continue;
            const at = held.mapToItem(contentItem, 0, 0).y;
            if (at < contentY)
                contentY = Math.max(0, at - 12);
            else if (at + held.height > contentY + height)
                contentY = Math.min(at - 12, Math.max(0, Math.min(at + held.height + 12, contentHeight) - height));
            return;
        }
    }

    Column {
        width: parent.width
        spacing: 6
        Avatar { anchors.horizontalCenter: parent.horizontalCenter; size: 96; name: ChatInfo.name; path: Chat.avatar }
        EditableLine {
            name: "details-name"
            text: ChatInfo.name
            change: T.of("Rename")
            offered: ChatInfo.renames
            busy: ChatInfo.naming
            onWritten: text => ChatInfo.rename(text)
        }
        Row {
            anchors.horizontalCenter: parent.horizontalCenter
            visible: ChatInfo.connection !== ""
            spacing: 6
            Icon { id: network; name: ChatInfo.networkIcon; size: 14; color: Theme.dim; anchors.verticalCenter: parent.verticalCenter }
            Txt { objectName: "details-connection"; width: Math.min(Math.ceil(implicitWidth), page.width - 60); text: ChatInfo.connection; color: Theme.dim; font.pixelSize: Theme.small }
        }
    }

    // Something that is known of it.
    component Fact: Item {
        id: fact
        property string caption
        default property alias value: inside.data
        width: parent ? parent.width : 0
        height: visible ? inside.y + inside.height + 12 : 0
        Txt { id: caption; visible: text !== ""; x: 14; y: 10; width: parent.width - 28; text: fact.caption; color: Theme.dim; font.pixelSize: Theme.small; wrapMode: Text.NoWrap; elide: Text.ElideRight }
        Item { id: inside; x: 14; y: caption.visible ? caption.y + caption.height + 2 : 12; width: parent.width - 28; height: childrenRect.height }
        Rectangle {
            visible: fact.parent?.tail !== fact
            anchors { left: parent.left; right: parent.right; bottom: parent.bottom; leftMargin: 12; rightMargin: 12 }
            height: 1
            color: Theme.line
        }
    }
    Group {
        visible: ["topic", "address", "about", "presence"].some(section => page.has(section))
        Fact {
            visible: page.has("topic")
            caption: T.of("Topic")
            EditableLine {
                name: "details-topic"
                several: true
                text: ChatInfo.topic
                change: T.of("Describe")
                offered: ChatInfo.describes
                busy: ChatInfo.describing
                onWritten: text => ChatInfo.describe(text)
            }
        }
        // The others say by themselves what they are.
        Fact { visible: page.has("address"); caption: ChatInfo.numbered ? T.of("Number") : ""; CopyText { objectName: "details-address"; width: parent.width; text: ChatInfo.address } }
        Fact { visible: page.has("about"); CopyText { objectName: "details-about"; width: parent.width; text: ChatInfo.about } }
        Fact { visible: page.has("presence"); Txt { objectName: "details-presence"; width: parent.width; text: ChatInfo.presence; wrapMode: Text.NoWrap; elide: Text.ElideRight } }
    }

    Group {
        visible: ["media", "mute", "keep", "search"].some(section => page.has(section))
        ActionRow { objectName: "details-media"; visible: page.has("media"); name: "pictures"; title: T.of("Media"); arrow: true; onClicked: page.mediaWanted() }
        ActionRow {
            id: mute
            objectName: "details-mute"
            visible: page.has("mute")
            name: ChatInfo.muted ? "bell" : "bell-off"
            title: ChatInfo.muted ? T.of("Unmute") : T.of("Mute")
            tappable: true
            onClicked: {
                const spans = ChatMenu.entriesOf(Chat.account, Chat.chat).find(entry => entry.name === "mute")?.entries;
                if (spans)
                    Ui.menu(mute, spans, undefined, { sheet: true });
                else
                    ChatMenu.act(Chat.account, Chat.chat, "unmute");
            }
        }
        ActionRow {
            id: keep
            objectName: "details-keep"
            visible: page.has("keep")
            name: "star"
            title: T.of("Keep the media of this conversation")
            tappable: true
            Accessible.role: Accessible.CheckBox
            Accessible.checked: Chat.keepMedia
            onClicked: Chat.setKeepMedia(!Chat.keepMedia)
            Toggle { on: Chat.keepMedia; focusPolicy: Qt.NoFocus; Accessible.ignored: true; onClicked: keep.clicked() }
        }
        ActionRow { objectName: "details-search"; visible: page.has("search"); name: "search"; title: T.of("Search in this chat"); tappable: true; onClicked: page.searchWanted() }
    }

    Column {
        id: people
        visible: page.has("members")
        width: parent.width
        spacing: 8
        FontMetrics { id: letters; font.family: Qt.application.font.family; font.pixelSize: Theme.fontSize }
        FontMetrics { id: small; font.family: Qt.application.font.family; font.pixelSize: Theme.small }
        Txt { objectName: "members-heading"; width: parent.width; leftPadding: 4; text: ChatInfo.heading; font.weight: Font.DemiBold }
        SearchField {
            id: field
            objectName: "members-field"
            visible: ChatInfo.members.many
            width: parent.width
            hint: T.of("Search members")
            onTextChanged: ChatInfo.members.query = text
            // Escape and Back take away what is written before the page.
            Keys.onShortcutOverride: event => event.accepted = length > 0 && (event.key === Qt.Key_Escape || event.key === Qt.Key_Back)
            Keys.onPressed: event => {
                if (length > 0 && (event.key === Qt.Key_Escape || event.key === Qt.Key_Back)) {
                    event.accepted = true;
                    clear();
                }
            }
            Connections {
                target: ChatInfo.members
                function onQueryChanged() { if (field.text !== ChatInfo.members.query) field.text = ChatInfo.members.query; }
            }
        }
        Rectangle {
            id: card
            visible: rows.height > 0
            width: parent.width
            height: rows.height
            radius: 12
            color: Theme.card
            Column {
                id: rows
                // Each is as high as the others, so that where one is does not
                // depend on what is in it.
                readonly property int each: Math.max(56, Math.ceil(letters.height + small.height) + 22)
                width: parent.width
                ActionRow {
                    objectName: "members-add"
                    visible: ChatInfo.adds && field.text === ""
                    height: visible ? rows.each : 0
                    title: T.of("Add members")
                    tappable: true
                    last: list.count === 0
                    lead: Component {
                        Rectangle {
                            width: 40
                            height: 40
                            radius: 20
                            color: Qt.alpha(Theme.text, 0.1)
                            Icon { anchors.centerIn: parent; name: "plus"; size: 20 }
                        }
                    }
                    onClicked: page.addWanted()
                }
                Item {
                    id: everybody
                    width: parent.width
                    height: list.count * rows.each
                    // Two hundred of them are not made when a few are seen.
                    readonly property real at: people.y + card.y + rows.y + y + 16
                    readonly property int from: Math.floor((page.contentY - at) / 400) * 400 - 400
                    readonly property int to: from + 1600 + page.height
                    Repeater {
                        id: list
                        model: ChatInfo.members
                        Loader {
                            id: place
                            required property int index
                            required property string member
                            required property string name
                            required property string face
                            required property string detail
                            required property string avatar
                            required property string mark
                            required property bool able
                            required property bool busy
                            width: everybody.width
                            height: rows.each
                            y: index * rows.each
                            active: y + height > everybody.from && y < everybody.to
                            sourceComponent: MemberRow {
                                id: one
                                width: place.width
                                height: place.height
                                member: place.member
                                title: place.name
                                subtitle: place.detail
                                face: place.face
                                avatar: place.avatar
                                mark: place.mark
                                able: place.able
                                busy: place.busy
                                last: place.index === list.count - 1
                                onMenuWanted: at => page.menuOf(one, at)
                            }
                        }
                    }
                }
                Txt {
                    objectName: "members-nothing"
                    visible: ChatInfo.members.nothing
                    width: parent.width
                    topPadding: 16
                    bottomPadding: 16
                    horizontalAlignment: Text.AlignHCenter
                    text: T.of("No results")
                    color: Theme.dim
                }
            }
        }
        Txt { objectName: "members-note"; visible: text !== ""; width: parent.width; leftPadding: 4; rightPadding: 4; text: ChatInfo.note; color: Theme.dim; font.pixelSize: Theme.small }
    }

    Group {
        visible: page.has("danger")
        Repeater {
            model: ChatInfo.danger
            ActionRow {
                required property var modelData
                objectName: "details-danger"
                name: modelData.icon
                title: modelData.text
                ink: modelData.danger ? Theme.error : Theme.text
                tappable: true
                onClicked: ChatMenu.act(Chat.account, Chat.chat, modelData.name)
            }
        }
    }
}
