// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
import QtQuick
import Confluence

AppDialog {
    id: dialog
    title: T.of("WhatsApp · ARTON")
    wide: 460
    tall: 820
    property string action
    property string file
    readonly property bool pairing: action === "pair"
    property bool typed: false
    property string packMessage
    function go(spec) {
        action = spec.action;
        file = spec.file;
        typed = false;
        packMessage = "";
    }
    onOpened: surface.start(action, file)
    onClosed: surface.stop()
    Connections {
        target: SignIn
        function onLeftChanged() { if (dialog.pairing && SignIn.expired) dialog.close(); }
        function onStepChanged() { if (dialog.pairing && (SignIn.step !== "code" || SignIn.expired)) dialog.close(); }
    }
    Connections {
        target: Ui.host
        function onVisibleChanged() { surface.input(Ui.host.visible ? "resume" : "pause"); }
        function onVisibilityChanged() { surface.input(Ui.host.visibility === Window.Minimized ? "pause" : "resume"); }
    }
    actions: Component {
        IconButton { enabled: surface.ready; name: "undo"; text: T.of("Back"); onClicked: surface.input("back") }
    }
    Txt {
        id: how
        visible: dialog.pairing
        width: parent.width
        leftPadding: 12
        rightPadding: 12
        font.pixelSize: Theme.small
        color: Theme.dim
        text: T.of("Choose Link with phone number in WhatsApp. Tap the code field first.")
    }
    OfficialView {
        id: surface
        onPackResult: added => {
            if (dialog.action === "stickers")
                dialog.packMessage = added ? T.of("Pack added to WhatsApp.") : T.of("WhatsApp did not add the pack. Check your session and try again.");
        }
        objectName: "official-surface"
        anchors { top: parent.top; topMargin: how.visible ? how.height : 0; left: parent.left; right: parent.right; bottom: footer.top }
        MouseArea {
            anchors.fill: parent
            enabled: surface.ready && !surface.controls.length
            preventStealing: true
            onPressed: m => surface.pointer("down", m.x, m.y)
            onPositionChanged: m => surface.pointer("move", m.x, m.y)
            onReleased: m => surface.pointer("up", m.x, m.y)
            onCanceled: surface.pointer("cancel", 0, 0)
        }
        Scroller {
            visible: surface.controls.length > 0
            centered: true
            Group {
                Repeater {
                    model: surface.controls
                    Column {
                        id: field
                        required property var modelData
                        required property int index
                        readonly property string role: modelData[0]
                        readonly property var value: modelData[1]
                        width: parent.width
                        enabled: modelData[2]
                        ActionRow {
                            visible: field.role !== "choice"
                            title: field.role === "progress" ? field.value + "%" : String(field.value)
                            tappable: !["label", "progress", "choice"].includes(field.role)
                            arrow: field.role === "button"
                            onClicked: surface.activate(field.index)
                            Toggle {
                                anchors.verticalCenter: parent.verticalCenter
                                visible: !["button", "label", "progress", "choice"].includes(field.role)
                                on: field.role.endsWith("on")
                                onClicked: surface.activate(field.index)
                            }
                        }
                        Repeater {
                            model: field.role === "choice" ? field.value[1] : []
                            ActionRow {
                                required property int index
                                required property string modelData
                                title: modelData
                                current: index === field.value[0]
                                tappable: true
                                onClicked: surface.activate(field.index, index)
                            }
                        }
                    }
                }
            }
        }
        Txt {
            anchors.centerIn: parent
            horizontalAlignment: Text.AlignHCenter
            width: parent.width - 36
            visible: !surface.ready
            text: dialog.packMessage ? dialog.packMessage
                  : !surface.failed ? T.of("Waiting for WhatsApp in ARTON…")
                  : dialog.action === "stickers" ? T.of("The sticker view ended. Check the pack in WhatsApp. If it did not open, check your session and update ARTON.")
                  : T.of("WhatsApp closed or access ended. Check Interfaces in ARTON and try again.")
        }
    }
    Item {
        id: footer
        anchors { bottom: parent.bottom; left: parent.left; right: parent.right }
        visible: surface.controls.length === 0
        height: visible ? 64 : 0
        enabled: surface.ready
        Row {
            visible: dialog.pairing
            anchors.centerIn: parent
            spacing: 8
            Txt { text: dialog.pairing ? SignIn.code.join("-") : ""; anchors.verticalCenter: parent.verticalCenter }
            TextButton {
                enabled: !dialog.typed && !SignIn.expired && SignIn.step === "code"
                suggested: true
                text: T.of("Enter my code")
                onClicked: { surface.input("text", SignIn.code.join("")); dialog.typed = true; }
            }
        }
        Row {
            visible: !dialog.pairing
            anchors.centerIn: parent
            Field {
                id: entry
                width: footer.width - 140
                label: T.of("Text for the selected field")
                onAccepted: { surface.input("text", text); clear(); }
            }
            IconButton { anchors.verticalCenter: parent.verticalCenter; name: "edit"; text: T.of("Insert text"); onClicked: entry.accepted() }
            IconButton { anchors.verticalCenter: parent.verticalCenter; name: "back"; text: T.of("Backspace"); onClicked: surface.input("backspace") }
            IconButton { anchors.verticalCenter: parent.verticalCenter; name: "reply"; text: T.of("Enter"); onClicked: surface.input("enter") }
        }
    }
}
