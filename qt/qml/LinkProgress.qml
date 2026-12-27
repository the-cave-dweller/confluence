// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
import QtQuick
import Confluence

// The steps that the daemon asks for while an account is linked, one page
// after another.
Scroller {
    id: page
    property bool fromArton: false
    property bool narrow: false
    readonly property string step: SignIn.step
    readonly property bool android: SignIn.android
    // The user looks for another way of the same network.
    signal elsewhere()

    component Words: Txt { width: parent.width; horizontalAlignment: Text.AlignHCenter }
    component Middle: TextButton { anchors.horizontalCenter: parent.horizontalCenter }

    most: 420
    centered: true
    spacing: 18
    onStepChanged: appear.restart()
    NumberAnimation { id: appear; target: page.contentItem; property: "opacity"; from: 0; to: 1; duration: Motion.quick }

    // The code for a phone, dark on white whatever the theme.
    Rectangle {
        objectName: "qr-card"
        visible: page.step === "qr" && qr.valid
        anchors.horizontalCenter: parent.horizontalCenter
        width: qr.width + 24
        height: width
        radius: 16
        color: "#ffffff"
        border.width: Theme.dark ? 0 : 1
        border.color: "#26000000"
        QrItem {
            id: qr
            objectName: "qr"
            readonly property var network: SignIn.networks.find(network => network.id === SignIn.network) ?? null
            anchors.centerIn: parent
            width: Math.max(180, Math.min(280, page.width - 48))
            height: width
            text: page.step === "qr" ? SignIn.words : ""
            Accessible.role: Accessible.Graphic
            Accessible.name: SignIn.network === "telegram"
                ? T.of("In Telegram on your phone open Settings, Devices, Link desktop device and scan this code.")
                : T.of("In WhatsApp open Linked devices, choose Link a device and scan this code.")
            // So much can be covered and it is still read.
            Rectangle {
                anchors.centerIn: parent
                visible: qr.network !== null
                width: Math.round(qr.width * 0.18)
                height: width
                radius: width / 2
                color: "#ffffff"
                NetworkCircle { anchors.centerIn: parent; size: parent.width - 8; name: qr.network?.icon ?? ""; color: qr.network?.color ?? "transparent" }
            }
        }
    }

    // A code too long to draw is shown as it is.
    Words { visible: page.step === "qr" && !qr.valid; text: visible ? SignIn.words : ""; wrapMode: Text.WrapAnywhere }

    LinkSteps { objectName: "steps"; visible: SignIn.way.length > 0; steps: SignIn.way; at: SignIn.at }

    // Working.
    Spinner { visible: page.step === "working"; anchors.horizontalCenter: parent.horizontalCenter }
    Words { objectName: "link-words"; visible: page.step === "working" || page.step === "input"; text: SignIn.words }

    // The browser goes on.
    Words { visible: page.step === "browser"; text: T.of("Open this address to continue:") }
    CopyText {
        visible: page.step === "browser"
        width: parent.width
        text: visible ? SignIn.words : ""
        wrapMode: TextEdit.WrapAnywhere
        horizontalAlignment: TextEdit.AlignHCenter
        font.pixelSize: Theme.small
    }
    Middle { objectName: "open-browser"; visible: page.step === "browser"; suggested: true; text: T.of("Open in browser"); onClicked: App.openAddress(SignIn.words) }

    // Something to type.
    Group {
        visible: page.step === "input"
        Field {
            id: answer
            objectName: "answer"
            label: SignIn.secret ? T.of("Password") : SignIn.numeric ? T.of("Code") : T.of("Your answer")
            secret: SignIn.secret
            digits: SignIn.numeric
            last: true
            onAccepted: page.send()
            // One that is whole goes by itself.
            onTextEdited: {
                if (SignIn.typed(text))
                    clear();
            }
            onVisibleChanged: {
                clear();
                if (visible)
                    forceActiveFocus();
            }
        }
    }
    function send() {
        const text = answer.text;
        if (!SignIn.ready(text))
            return;
        answer.clear();
        SignIn.answer(text);
    }
    Middle { objectName: "answer-send"; visible: page.step === "input"; suggested: true; enabled: SignIn.ready(answer.text); text: T.of("Continue"); onClicked: page.send() }

    // A code to type on the phone, and how long it can be.
    Column {
        visible: page.step === "code"
        width: parent.width
        spacing: 12
        CodeBoxes {
            objectName: "pair-code"
            anchors.horizontalCenter: parent.horizontalCenter
            narrow: page.narrow
            groups: SignIn.code
            opacity: SignIn.expired ? 0.4 : 1
            Accessible.description: page.android
                ? T.of("WhatsApp for Android runs on this device: open it and paste the code, or let Confluence type it.")
                : T.of("In WhatsApp open Linked devices, choose Link a device, then Link with phone number, and type this code.")
        }
        Words { objectName: "code-left"; visible: SignIn.left !== ""; text: SignIn.left; color: Theme.dim }
    }
    Column {
        visible: page.step === "code"
        width: parent.width
        spacing: 12
        Middle { objectName: "arton-pair"; visible: page.fromArton && !SignIn.expired; suggested: true; text: T.of("Open WhatsApp in ARTON"); onClicked: Ui.host.official("pair", "") }
        Middle { objectName: "android-open"; visible: page.android && !SignIn.expired; suggested: true; text: T.of("Open WhatsApp for Android"); onClicked: SignIn.openAndroid() }
        Middle { objectName: "android-type"; visible: page.android && !SignIn.expired; enabled: !SignIn.typing; text: T.of("Type it for me"); onClicked: SignIn.typeInAndroid() }
        // The button says so itself: a note would lie over it.
        Middle { objectName: "code-copy"; visible: !SignIn.expired; text: SignIn.copied ? T.of("Code copied") : T.of("Copy code"); onClicked: SignIn.copyCode() }
        Middle { objectName: "code-again"; visible: SignIn.expired; suggested: true; text: T.of("Try again"); onClicked: SignIn.again() }
    }

    // It did not work.
    Column {
        visible: page.step === "failed"
        width: parent.width
        spacing: 12
        Icon { anchors.horizontalCenter: parent.horizontalCenter; name: "warning"; size: 64; color: Theme.dim }
        Words { text: T.of("Could not link the account"); font.pixelSize: Theme.fontSize + 4; font.weight: Font.Bold }
        Words { objectName: "link-problem"; visible: text !== ""; text: page.step === "failed" ? SignIn.words : "" }
        Item { width: 1; height: 1 }
        Middle { objectName: "link-again"; suggested: true; text: T.of("Try again"); onClicked: SignIn.again() }
        Middle { objectName: "link-elsewhere"; text: T.of("Use another method"); onClicked: page.elsewhere() }
    }

    // It did, and says who is there now.
    Column {
        objectName: "linked"
        visible: page.step === "done"
        width: parent.width
        spacing: 18
        Item {
            anchors.horizontalCenter: parent.horizontalCenter
            width: 72
            height: 72
            Avatar { size: 72; name: SignIn.account.known ? SignIn.account.name : "" }
            Rectangle {
                id: mark
                anchors { right: parent.right; bottom: parent.bottom }
                width: 28
                height: 28
                radius: 14
                color: Theme.accent
                border.width: 2
                border.color: Theme.window
                Icon { anchors.centerIn: parent; name: "check"; size: 16; color: Theme.onAccent }
                NumberAnimation on scale { running: page.step === "done"; from: 0; to: 1; duration: Motion.normal; easing.type: Easing.OutBack }
            }
        }
        Column {
            width: parent.width
            spacing: 6
            Words { text: SignIn.account.name ?? ""; font.pixelSize: Theme.fontSize + 6; font.weight: Font.Bold }
            Words { visible: text !== ""; text: SignIn.account.address ?? ""; color: Theme.dim }
        }
        Words { text: T.of("Bringing your chats…") }
    }
}
