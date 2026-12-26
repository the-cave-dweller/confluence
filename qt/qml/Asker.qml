// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
import QtQuick
import QtQuick.Templates as Base
import Confluence

// A question with two answers, or more of them one over the other, and a line
// to write in, something to tick or something to choose when it asks for one.
Base.Popup {
    id: asker
    property var question: ({})
    property bool answered: false
    property bool ticked: false
    // What it says under its title, which a tick can change.
    readonly property string body: (ticked && question.ticked ? question.ticked : question.text) ?? ""

    function start(what) {
        question = what;
        answered = false;
        ticked = false;
        entry.text = what.first ?? "";
        entry.selectAll();
        open();
        if (what.label)
            entry.forceActiveFocus();
        // What cannot be undone is not what a key does first.
        else if (what.destructive)
            cancel.forceActiveFocus();
    }
    function accept() {
        if (question.label && entry.text.trim() === "")
            return;
        answered = true;
        const answer = question.content ? extra.item.answer : question.tick ? ticked : entry.text;
        const yes = question.yes;
        close();
        yes(answer);
    }

    function go(way) {
        answered = true;
        const run = way.run;
        close();
        run();
    }

    parent: Base.Overlay.overlay
    modal: true
    focus: true
    padding: 20
    closePolicy: Base.Popup.CloseOnEscape
    width: parent ? Math.min(400, parent.width - 32) : 0
    height: Math.min(implicitHeight, parent ? parent.height - 32 : 0)
    implicitHeight: words.height + 40 + buttons.height + 20
    x: parent ? Math.round((parent.width - width) / 2) : 0
    y: parent ? Math.round((parent.height - height) / 2) : 0
    onClosed: {
        if (!answered && question.no)
            question.no();
        entry.clear();
    }
    Base.Overlay.modal: Rectangle { color: "#80000000" }
    background: Rectangle { color: Theme.window; radius: 14; border.width: 1; border.color: Theme.line }
    contentItem: Item {
        Flickable {
            anchors { top: parent.top; left: parent.left; right: parent.right; bottom: buttons.top; bottomMargin: 20 }
            contentHeight: words.height
            clip: true
            boundsBehavior: Flickable.StopAtBounds
            Column {
                id: words
                width: parent.width
                spacing: 12
                Txt {
                    width: parent.width
                    text: asker.question.title ?? ""
                    font.pixelSize: Theme.fontSize + 3
                    font.weight: Font.DemiBold
                    horizontalAlignment: Text.AlignHCenter
                }
                Txt {
                    visible: text !== ""
                    width: parent.width
                    text: asker.body
                    horizontalAlignment: Text.AlignHCenter
                    maximumLineCount: 12
                    elide: Text.ElideRight
                }
                Group {
                    visible: !!asker.question.label
                    Field {
                        id: entry
                        label: asker.question.label ?? ""
                        secret: !!asker.question.secret
                        last: true
                        onAccepted: asker.accept()
                    }
                }
                Group {
                    visible: !!asker.question.tick
                    ActionRow {
                        objectName: "ask-tick"
                        title: asker.question.tick ?? ""
                        tappable: true
                        last: true
                        Accessible.role: Accessible.CheckBox
                        Accessible.checked: asker.ticked
                        onClicked: asker.ticked = !asker.ticked
                        lead: Component { Tick { on: asker.ticked } }
                    }
                }
                Loader {
                    id: extra
                    visible: item !== null
                    width: parent.width
                    active: asker.visible
                    sourceComponent: asker.question.content ?? null
                }
            }
        }
        Column {
            id: buttons
            anchors { left: parent.left; right: parent.right; bottom: parent.bottom }
            spacing: 8
            Repeater {
                model: asker.question.ways ?? []
                TextButton {
                    required property var modelData
                    objectName: "ask-way"
                    width: buttons.width
                    text: modelData.text
                    destructive: true
                    onClicked: asker.go(modelData)
                }
            }
            TextButton {
                objectName: "ask-cancel"
                visible: asker.question.ways !== undefined
                width: parent.width
                text: T.of("Cancel")
                onClicked: asker.close()
            }
            // Side by side, or one over the other where the words are long.
            Item {
                id: two
                readonly property real half: (width - 12) / 2
                readonly property bool stacked: longest.advanceWidth + 32 > half
                visible: asker.question.ways === undefined
                width: parent.width
                height: stacked ? 96 : 44
                TextMetrics { id: longest; font.family: Qt.application.font.family; font.pixelSize: Theme.fontSize; font.weight: Font.DemiBold; text: asker.question.action ?? "" }
                TextButton {
                    id: cancel
                    objectName: "ask-cancel"
                    y: two.stacked ? 52 : 0
                    width: two.stacked ? two.width : two.half
                    text: T.of("Cancel")
                    onClicked: asker.close()
                    Keys.onReturnPressed: clicked()
                    Keys.onEnterPressed: clicked()
                }
                TextButton {
                    objectName: "ask-accept"
                    x: two.stacked ? 0 : two.half + 12
                    width: cancel.width
                    text: asker.question.action ?? ""
                    suggested: !asker.question.destructive
                    destructive: !!asker.question.destructive
                    enabled: extra.item?.ready ?? true
                    onClicked: asker.accept()
                    Keys.onReturnPressed: clicked()
                    Keys.onEnterPressed: clicked()
                }
            }
        }
    }
}
