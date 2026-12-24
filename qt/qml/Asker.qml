// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
import QtQuick
import QtQuick.Templates as Base
import Confluence

// A question with two answers, or more of them one over the other, and a line
// to write in or something to choose when it asks for one.
Base.Popup {
    id: asker
    property var question: ({})
    property bool answered: false

    function start(what) {
        question = what;
        answered = false;
        entry.clear();
        open();
        if (what.label)
            entry.forceActiveFocus();
    }
    function accept() {
        if (question.label && entry.text.trim() === "")
            return;
        answered = true;
        const answer = question.content ? extra.item.answer : entry.text;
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
                    width: parent.width
                    text: asker.question.text ?? ""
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
            Row {
                visible: asker.question.ways === undefined
                width: parent.width
                spacing: 12
                TextButton {
                    objectName: "ask-cancel"
                    width: (parent.width - 12) / 2
                    text: T.of("Cancel")
                    onClicked: asker.close()
                }
                TextButton {
                    objectName: "ask-accept"
                    width: (parent.width - 12) / 2
                    text: asker.question.action ?? ""
                    suggested: !asker.question.destructive
                    destructive: !!asker.question.destructive
                    enabled: extra.item?.ready ?? true
                    onClicked: asker.accept()
                }
            }
        }
    }
}
