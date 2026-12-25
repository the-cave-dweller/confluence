// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
import QtQuick
import QtQuick.Templates as Base
import Confluence

// Begins a conversation with somebody, or makes a group on a page of its own.
AppDialog {
    id: dialog
    property bool group: false
    readonly property var people: of(group)
    signal begun(string account, string chat)
    function of(group) { return group ? NewChat.members : NewChat.people; }
    function pick(contact) {
        if (group)
            NewChat.members.turn(contact);
        else
            NewChat.begin(contact);
    }

    title: group ? T.of("New group") : T.of("New conversation")
    wide: 420
    tall: 620
    canGoBack: group
    onGoBack: group = false
    // A key leaves the page of the group as its arrow does.
    closePolicy: group ? Base.Popup.NoAutoClose : Base.Popup.CloseOnEscape
    Shortcut {
        sequences: ["Back", "Esc"]
        enabled: dialog.opened && dialog.group && !Ui.host.menus.opened
        // Later: from then on the same key closes the dialog.
        onActivated: Qt.callLater(() => { dialog.group = false; })
    }
    onAboutToShow: {
        NewChat.open();
        // Asked for again while it goes away, it is still the last one.
        group = false;
        field.text = "";
        // On a phone the keyboard would hide half of the contacts.
        if (!narrow)
            field.forceActiveFocus();
    }
    onClosed: NewChat.close()
    onGroupChanged: {
        // Each page keeps what was looked for in it, that of the group for as
        // long as the account is the same.
        if (group)
            NewChat.openGroup();
        field.text = of(group).query;
        list.positionViewAtBeginning();
    }
    Connections {
        target: NewChat
        function onBegun(account, chat) {
            dialog.close();
            dialog.begun(account, chat);
        }
        // An account that is gone, or signed out, makes none.
        function onChanged() {
            if (!NewChat.groups)
                dialog.group = false;
        }
    }

    Column {
        id: top
        x: 12
        width: parent.width - 24
        spacing: 8
        // With which account, where there is more than one for it.
        Base.AbstractButton {
            id: account
            objectName: "new-account"
            visible: !dialog.group && NewChat.accounts.length > 1
            width: parent.width
            height: 44
            text: NewChat.accounts.find(one => one.id === NewChat.account)?.name ?? ""
            Accessible.role: Accessible.ComboBox
            Accessible.name: text
            onClicked: Ui.menu(account, NewChat.accounts.map(one => ({ text: one.name, checked: one.id === NewChat.account, run: () => NewChat.account = one.id })))
            background: Rectangle {
                radius: 12
                color: account.pressed || account.hovered ? Theme.press : Theme.card
                border.width: account.visualFocus ? 2 : 1
                border.color: account.visualFocus ? Theme.accentText : Theme.line
            }
            contentItem: Item {
                Txt {
                    anchors { left: parent.left; leftMargin: 14; right: arrow.left; rightMargin: 8; verticalCenter: parent.verticalCenter }
                    text: account.text
                    wrapMode: Text.NoWrap
                    elide: Text.ElideRight
                }
                Icon { id: arrow; anchors { right: parent.right; rightMargin: 13; verticalCenter: parent.verticalCenter } name: "down"; size: 18; color: Theme.dim }
            }
        }
        // Those who are to be in the group. A tap takes one off.
        Flickable {
            visible: dialog.group && NewChat.members.chosen.length > 0
            width: parent.width
            height: Math.min(chips.height, 120)
            contentHeight: chips.height
            clip: true
            boundsBehavior: Flickable.StopAtBounds
            // The one that was just added is in sight.
            onContentHeightChanged: contentY = Math.max(0, contentHeight - height)
            Base.ScrollBar.vertical: Bar {}
            Flow {
                id: chips
                width: parent.width
                spacing: 6
                Repeater {
                    model: NewChat.members.chosen
                    Base.AbstractButton {
                        id: chip
                        required property var modelData
                        objectName: "person-chip"
                        width: Math.min(chips.width, Math.ceil(who.implicitWidth) + 44)
                        height: dialog.narrow ? 44 : 32
                        text: modelData.name
                        Accessible.name: T.of("Remove") + " " + text
                        onClicked: NewChat.members.turn(modelData.contact)
                        background: Rectangle {
                            radius: height / 2
                            color: chip.pressed || chip.hovered ? Qt.alpha(Theme.text, 0.16) : Theme.press
                            border.width: chip.visualFocus ? 2 : 0
                            border.color: Theme.accentText
                        }
                        contentItem: Item {
                            Txt {
                                id: who
                                anchors { left: parent.left; leftMargin: 14; right: cross.left; rightMargin: 6; verticalCenter: parent.verticalCenter }
                                text: chip.text
                                wrapMode: Text.NoWrap
                                elide: Text.ElideRight
                            }
                            Icon { id: cross; anchors { right: parent.right; rightMargin: 10; verticalCenter: parent.verticalCenter } name: "close"; size: 14; color: Theme.dim }
                        }
                    }
                }
            }
        }
        SearchField {
            id: field
            objectName: "person-field"
            width: parent.width
            hint: T.of("Type a name, a number or an address")
            onTextChanged: dialog.of(dialog.group).query = text
            // The first one is the one that was typed for.
            onAccepted: dialog.people.enter()
        }
    }

    ListView {
        id: list
        objectName: "people"
        anchors { top: top.bottom; topMargin: 6; left: parent.left; right: parent.right; bottom: end.top }
        clip: true
        boundsBehavior: Flickable.StopAtBounds
        model: dialog.people
        Base.ScrollBar.vertical: Bar {}
        header: PersonRow {
            objectName: "new-group"
            visible: !dialog.group && NewChat.groups
            width: list.width
            height: visible ? implicitHeight : 0
            // It is what the list begins with once it is there.
            onHeightChanged: Qt.callLater(list.positionViewAtBeginning)
            name: T.of("New group")
            sign: "people"
            onClicked: dialog.group = true
        }
        delegate: PersonRow {
            required name
            required avatar
            required detail
            required property string contact
            required property bool chosen
            objectName: "person"
            width: list.width
            ticks: dialog.group
            ticked: chosen
            enabled: !NewChat.busy
            onClicked: dialog.pick(contact)
        }
        Connections {
            target: dialog.people
            function onQueryChanged() { list.positionViewAtBeginning(); }
            function onPicked(contact) {
                dialog.pick(contact);
                // The next name takes the place of this one.
                field.selectAll();
            }
        }
    }
    Item {
        anchors.fill: list
        visible: list.count === 0
        Spinner { anchors.centerIn: parent; visible: dialog.people.busy; size: 28 }
        Txt {
            objectName: "nobody"
            anchors.centerIn: parent
            visible: !dialog.people.busy
            width: Math.min(parent.width - 48, 320)
            horizontalAlignment: Text.AlignHCenter
            text: dialog.people.trouble || T.of("No results")
            color: Theme.dim
        }
    }
    // The conversation is being made.
    Spinner {
        anchors { horizontalCenter: list.horizontalCenter; bottom: list.bottom; bottomMargin: 16 }
        visible: !dialog.group && NewChat.busy
    }

    // What makes the group, always in sight.
    Item {
        id: end
        visible: dialog.group
        anchors { left: parent.left; right: parent.right; bottom: parent.bottom }
        height: !dialog.group ? 0 : note.text !== "" ? note.height + 74 : 68
        Rectangle { width: parent.width; height: 1; color: Theme.line }
        Base.TextField {
            id: entry
            objectName: "group-name"
            anchors { left: parent.left; leftMargin: 12; right: create.left; rightMargin: 8 }
            y: 12
            height: 44
            leftPadding: 14
            rightPadding: 14
            enabled: !NewChat.busy
            text: NewChat.name
            color: Theme.text
            selectionColor: Theme.accent
            selectedTextColor: Theme.onAccent
            font.pixelSize: Theme.fontSize
            verticalAlignment: TextInput.AlignVCenter
            selectByMouse: true
            Accessible.name: T.of("Group name")
            onTextEdited: NewChat.name = text
            onAccepted: if (NewChat.complete) NewChat.create()
            onPressAndHold: event => edit.openAt(Qt.point(event.x, event.y))
            EditMenu { id: edit; editor: entry }
            background: Rectangle {
                radius: 12
                color: Theme.card
                border.width: 1
                border.color: entry.activeFocus ? Theme.accent : Theme.line
                Txt {
                    visible: entry.length === 0 && !entry.preeditText
                    x: 14
                    width: parent.width - 28
                    anchors.verticalCenter: parent.verticalCenter
                    text: T.of("Group name")
                    color: Theme.dim
                    wrapMode: Text.NoWrap
                    elide: Text.ElideRight
                }
            }
        }
        TextButton {
            id: create
            objectName: "group-create"
            anchors { right: parent.right; rightMargin: 12 }
            y: 12
            suggested: true
            text: NewChat.busy ? "" : T.of("Create")
            Accessible.name: T.of("Create")
            width: Math.max(implicitWidth, 88)
            enabled: NewChat.complete && !NewChat.busy
            onClicked: NewChat.create()
            Spinner { anchors.centerIn: parent; visible: NewChat.busy; size: 24 }
        }
        Txt {
            id: note
            objectName: "group-note"
            x: 14
            y: 62
            width: parent.width - 28
            visible: text !== ""
            text: NewChat.problem || (NewChat.members.chosen.length === 0 ? T.of("Add at least one person") : "")
            color: NewChat.problem ? Theme.error : Theme.dim
            font.pixelSize: Theme.small
        }
    }

    component PersonRow: Base.AbstractButton {
        id: row
        property string name
        property string avatar
        property string detail
        // Instead of a picture.
        property string sign
        property bool ticks: false
        property bool ticked: false
        implicitHeight: Math.max(52, words.implicitHeight + 12)
        text: name
        Accessible.name: detail ? name + ", " + detail : name
        Accessible.role: ticks ? Accessible.CheckBox : Accessible.Button
        Accessible.checked: ticked
        background: Item {
            Rectangle {
                anchors { fill: parent; leftMargin: 6; rightMargin: 6 }
                radius: 12
                color: row.pressed ? Theme.press : row.hovered || row.visualFocus ? Theme.hover : "transparent"
            }
        }
        contentItem: Item {
            Avatar { id: face; x: 16; size: 40; anchors.verticalCenter: parent.verticalCenter; name: row.name; path: row.avatar; visible: row.sign === "" }
            Rectangle {
                anchors.fill: face
                visible: row.sign !== ""
                radius: width / 2
                color: Qt.alpha(Theme.text, 0.1)
                Icon { anchors.centerIn: parent; name: row.sign; size: 20 }
            }
            Column {
                id: words
                anchors { left: face.right; leftMargin: 12; right: parent.right; rightMargin: row.ticks ? 50 : 16; verticalCenter: parent.verticalCenter }
                Txt { width: parent.width; text: row.name; font.weight: Font.DemiBold; wrapMode: Text.NoWrap; elide: Text.ElideRight }
                Txt { visible: text !== ""; width: parent.width; text: row.detail; color: Theme.dim; font.pixelSize: Theme.small; wrapMode: Text.NoWrap; elide: Text.ElideRight }
            }
            Tick { anchors { right: parent.right; rightMargin: 18; verticalCenter: parent.verticalCenter } visible: row.ticks; on: row.ticked; radius: 11 }
        }
    }
}
