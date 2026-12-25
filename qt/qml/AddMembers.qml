// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
import QtQuick
import QtQuick.Templates as Base
import Confluence

// Brings contacts into the group on screen. Those who can only be invited come
// back on a page of their own, without a way back from it.
AppDialog {
    id: dialog
    readonly property bool inviting: Adding.invited.length > 0
    title: T.of("Add members")
    wide: 420
    tall: 600
    foot: end.height
    onAboutToShow: {
        Adding.open();
        field.text = "";
        // On a phone the keyboard would hide half of the contacts.
        if (!narrow)
            field.forceActiveFocus();
    }
    onClosed: Adding.close()
    Connections {
        target: Adding
        function onDone() { dialog.close(); }
    }
    // The conversation is wanted, from outside or for one of its messages.
    Connections {
        target: App
        function onChatWanted() { dialog.close(); }
    }
    Connections {
        target: Chat
        function onHuntingChanged() { if (Chat.hunting) dialog.close(); }
    }

    Column {
        id: top
        visible: !dialog.inviting
        x: 12
        width: parent.width - 24
        spacing: 8
        PeopleChips {
            visible: some
            width: parent.width
            people: Adding.people
            small: !dialog.narrow
        }
        SearchField {
            id: field
            objectName: "person-field"
            width: parent.width
            hint: T.of("Type a name, a number or an address")
            onTextChanged: Adding.people.query = text
            // The first one is the one that was typed for.
            onAccepted: Adding.people.enter()
        }
    }
    ListView {
        id: list
        objectName: "people"
        visible: !dialog.inviting
        anchors { top: top.bottom; topMargin: 6; left: parent.left; right: parent.right; bottom: end.top }
        clip: true
        boundsBehavior: Flickable.StopAtBounds
        model: Adding.people
        Base.ScrollBar.vertical: Bar {}
        delegate: PersonRow {
            required name
            required avatar
            required detail
            required property string contact
            required property bool chosen
            objectName: "person"
            width: list.width
            ticks: true
            ticked: chosen
            enabled: !Adding.busy
            onClicked: Adding.people.turn(contact)
        }
        Connections {
            target: Adding.people
            function onQueryChanged() { list.positionViewAtBeginning(); }
            function onPicked(contact) {
                Adding.people.turn(contact);
                // The next name takes the place of this one.
                field.selectAll();
            }
        }
    }
    Item {
        anchors.fill: list
        visible: list.visible && list.count === 0
        Spinner { anchors.centerIn: parent; visible: Adding.people.busy; size: 28 }
        Txt {
            objectName: "nobody"
            anchors.centerIn: parent
            visible: !Adding.people.busy
            width: Math.min(parent.width - 48, 320)
            horizontalAlignment: Text.AlignHCenter
            text: Adding.people.trouble || T.of("No results")
            color: Theme.dim
        }
    }
    Item {
        id: end
        visible: !dialog.inviting
        anchors { left: parent.left; right: parent.right; bottom: parent.bottom }
        height: visible ? 68 : 0
        Rectangle { width: parent.width; height: 1; color: Theme.line }
        TextButton {
            objectName: "members-bring"
            x: 12
            y: 12
            width: parent.width - 24
            suggested: true
            text: Adding.busy ? "" : T.of("Add members")
            Accessible.name: T.of("Add members")
            enabled: Adding.complete
            onClicked: Adding.add()
            Spinner { anchors.centerIn: parent; visible: Adding.busy; size: 24 }
        }
    }

    Scroller {
        visible: dialog.inviting
        Group {
            Repeater {
                model: Adding.invited
                Item {
                    id: one
                    required property var modelData
                    readonly property string step: Adding.invitations[modelData.contact] ?? ""
                    objectName: "invited"
                    width: parent.width
                    height: words.height + 24
                    Avatar { x: 14; y: 12; size: 40; name: one.modelData.name; path: one.modelData.avatar }
                    Column {
                        id: words
                        x: 66
                        y: 12
                        width: parent.width - x - 14
                        spacing: 8
                        Txt { width: parent.width; height: Math.max(implicitHeight, 40); verticalAlignment: Text.AlignVCenter; text: T.fill("{} can only be invited", one.modelData.name) }
                        TextButton {
                            objectName: "invite"
                            visible: one.step === ""
                            text: T.of("Send invitation")
                            onClicked: Adding.invite(one.modelData.contact)
                        }
                        Row {
                            visible: one.step !== ""
                            height: 44
                            spacing: 8
                            Spinner { visible: one.step === "busy"; anchors.verticalCenter: parent.verticalCenter; size: 20 }
                            Icon { visible: one.step === "sent"; anchors.verticalCenter: parent.verticalCenter; name: "check"; size: 18; color: Theme.accentText }
                            Txt { objectName: "invite-sent"; visible: one.step === "sent"; anchors.verticalCenter: parent.verticalCenter; text: T.of("Sent"); color: Theme.dim }
                        }
                    }
                    Rectangle {
                        visible: one.parent?.tail !== one
                        anchors { left: parent.left; right: parent.right; bottom: parent.bottom; leftMargin: 12; rightMargin: 12 }
                        height: 1
                        color: Theme.line
                    }
                }
            }
        }
    }
}
