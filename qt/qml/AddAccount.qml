// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
import QtQuick
import Confluence

// Links an account: the network, how to sign in, and the steps the daemon
// asks for.
AppDialog {
    id: dialog
    // The pages behind the one shown.
    property var trail: []
    property string page: "networks"
    readonly property var titles: ({
        networks: T.of("What do you want to add?"), matrix: T.of("Matrix"), beeper: T.of("Beeper"), whatsapp: T.of("WhatsApp"),
        phone: T.of("WhatsApp"), telegram: T.of("Telegram"), progress: T.of("Add account"),
    })

    title: titles[page]
    canGoBack: trail.length > 0
    // Also from outside, to link an account of that network again.
    function go(next) {
        trail = trail.concat([page]);
        page = next;
    }
    onGoBack: {
        // Leaving the steps gives the link up.
        if (page === "progress")
            SignIn.cancel();
        page = trail[trail.length - 1];
        trail = trail.slice(0, -1);
    }
    function begin(start) {
        SignIn.begin(start);
        go("progress");
    }
    function digits(text) { return text.replace(/[^0-9]/g, ""); }
    onOpened: SignIn.prepare()
    onClosed: SignIn.cancel()
    Connections {
        target: SignIn
        function onLinked() { dialog.close(); }
    }

    Loader {
        anchors.fill: parent
        sourceComponent: ({ networks: networks, matrix: matrix, beeper: beeper, whatsapp: whatsapp, phone: phone, telegram: telegram, progress: progress })[dialog.page]
    }

    Component {
        id: networks
        Scroller {
            most: 420
            Group {
                ActionRow { objectName: "net-matrix"; arrow: true; name: "confluence-matrix-symbolic"; title: T.of("Matrix"); subtitle: T.of("Any Matrix homeserver"); onClicked: dialog.go("matrix") }
                ActionRow { objectName: "net-beeper"; arrow: true; name: "chat"; title: T.of("Beeper"); subtitle: T.of("Matrix with Beeper's bridges"); onClicked: dialog.go("beeper") }
                ActionRow { objectName: "net-whatsapp"; arrow: true; name: "confluence-whatsapp-symbolic"; title: T.of("WhatsApp"); subtitle: T.of("Direct, as a linked device"); onClicked: dialog.go("whatsapp") }
                ActionRow { objectName: "net-telegram"; arrow: true; last: !SignIn.demo; name: "confluence-telegram-symbolic"; title: T.of("Telegram"); subtitle: T.of("Direct, with your phone number or a QR code"); onClicked: dialog.go("telegram") }
                ActionRow { objectName: "net-demo"; arrow: true; last: true; visible: SignIn.demo; name: "flask"; title: T.of("Demo"); subtitle: T.of("Offline sample account"); onClicked: dialog.begin({ kind: "demo" }) }
            }
        }
    }

    Component {
        id: matrix
        Scroller {
            most: 420
            Group {
                Field { id: server; label: T.of("Homeserver"); text: "matrix.org"; inputMethodHints: Qt.ImhUrlCharactersOnly | Qt.ImhNoAutoUppercase }
                Field { id: user; label: T.of("User"); inputMethodHints: Qt.ImhNoAutoUppercase | Qt.ImhNoPredictiveText }
                Field { id: password; label: T.of("Password"); secret: true; last: true; onAccepted: signIn.clicked() }
            }
            TextButton {
                id: signIn
                anchors.horizontalCenter: parent.horizontalCenter
                suggested: true
                enabled: server.text.trim() !== "" && user.text.trim() !== "" && password.text !== ""
                text: T.of("Sign in")
                onClicked: {
                    if (!enabled)
                        return;
                    const start = { kind: "matrix_password", homeserver: server.text.trim(), user: user.text.trim(), password: password.text };
                    // Not kept on screen longer than needed.
                    password.clear();
                    dialog.begin(start);
                }
            }
            TextButton {
                anchors.horizontalCenter: parent.horizontalCenter
                enabled: server.text.trim() !== ""
                text: T.of("Sign in with the browser")
                onClicked: dialog.begin({ kind: "matrix_sso", homeserver: server.text.trim() })
            }
        }
    }

    Component {
        id: beeper
        Scroller {
            most: 420
            Group {
                Field { id: email; label: T.of("E-mail"); last: true; inputMethodHints: Qt.ImhEmailCharactersOnly | Qt.ImhNoAutoUppercase; onAccepted: ask.clicked() }
            }
            TextButton {
                id: ask
                anchors.horizontalCenter: parent.horizontalCenter
                suggested: true
                enabled: email.text.indexOf("@") > 0
                text: T.of("Send code")
                onClicked: if (enabled) dialog.begin({ kind: "beeper", email: email.text.trim() })
            }
        }
    }

    Component {
        id: whatsapp
        Scroller {
            most: 420
            Group {
                ActionRow { objectName: "wa-qr"; arrow: true; title: T.of("Link with a QR code"); subtitle: T.of("Scan it from WhatsApp on your phone"); onClicked: dialog.begin({ kind: "whatsapp_qr" }) }
                ActionRow {
                    objectName: "wa-phone"
                    arrow: true
                    last: !SignIn.androidHere
                    title: T.of("Link with the phone number")
                    subtitle: T.of("Type a code in WhatsApp on your phone")
                    onClicked: {
                        SignIn.android = false;
                        dialog.go("phone");
                    }
                }
                ActionRow {
                    objectName: "wa-android"
                    arrow: true
                    last: true
                    visible: SignIn.androidHere
                    title: T.of("Link from Android on this device")
                    subtitle: T.of("Uses WhatsApp inside Waydroid or Andromeda")
                    onClicked: {
                        SignIn.android = true;
                        dialog.go("phone");
                    }
                }
            }
        }
    }

    Component {
        id: phone
        Scroller {
            most: 420
            Group {
                Field { id: number; objectName: "wa-number"; label: T.of("Phone number with country code"); last: true; inputMethodHints: Qt.ImhDialableCharactersOnly; onAccepted: get.clicked() }
            }
            TextButton {
                id: get
                objectName: "wa-get"
                anchors.horizontalCenter: parent.horizontalCenter
                suggested: true
                enabled: dialog.digits(number.text).length >= 7
                text: T.of("Get code")
                onClicked: if (enabled) dialog.begin({ kind: "whatsapp_code", phone: dialog.digits(number.text) })
            }
        }
    }

    Component {
        id: telegram
        Scroller {
            id: telegramPage
            most: 420
            // The pair typed, or nothing for the daemon to use the one it has.
            function withPair(start) {
                if (SignIn.askTelegram) {
                    const id = parseInt(apiId.text.trim());
                    if (id > 0)
                        start.api_id = id;
                    start.api_hash = apiHash.text.trim();
                }
                return start;
            }
            Column {
                visible: SignIn.askTelegram
                width: parent.width
                spacing: 8
                Group {
                    title: T.of("API credentials")
                    Field { id: apiId; label: T.of("API ID"); inputMethodHints: Qt.ImhDigitsOnly }
                    Field { id: apiHash; label: T.of("API hash"); last: true; inputMethodHints: Qt.ImhNoAutoUppercase | Qt.ImhNoPredictiveText }
                }
                Txt {
                    width: parent.width
                    color: Theme.dim
                    font.pixelSize: Theme.small
                    leftPadding: 4
                    text: T.of("Needed the first time") + ". " + T.of("Telegram asks every program for its own credentials. Get yours at my.telegram.org, under API development tools.")
                }
            }
            TextButton {
                objectName: "tg-qr"
                anchors.horizontalCenter: parent.horizontalCenter
                suggested: true
                text: T.of("Sign in with a QR code")
                onClicked: dialog.begin(telegramPage.withPair({ kind: "telegram_qr" }))
            }
            Txt { width: parent.width; horizontalAlignment: Text.AlignHCenter; color: Theme.dim; text: T.of("Or with your phone number:") }
            Group {
                Field { id: tgNumber; label: T.of("Phone number with country code"); last: true; inputMethodHints: Qt.ImhDialableCharactersOnly; onAccepted: tgGet.clicked() }
            }
            TextButton {
                id: tgGet
                anchors.horizontalCenter: parent.horizontalCenter
                enabled: dialog.digits(tgNumber.text).length >= 7
                text: T.of("Get code")
                onClicked: if (enabled) dialog.begin(telegramPage.withPair({ kind: "telegram", phone: "+" + dialog.digits(tgNumber.text) }))
            }
        }
    }

    Component {
        id: progress
        Scroller {
            id: steps
            most: 420
            centered: true
            readonly property string step: SignIn.step
            component Words: Txt { width: parent.width; horizontalAlignment: Text.AlignHCenter }

            Icon { visible: steps.step === "failed"; anchors.horizontalCenter: parent.horizontalCenter; name: "warning"; size: 64; color: Theme.dim }
            Words { visible: steps.step === "failed"; text: T.of("Could not link the account"); font.pixelSize: Theme.fontSize + 4; font.weight: Font.Bold }
            Spinner { visible: steps.step === "working"; anchors.horizontalCenter: parent.horizontalCenter }
            Words { visible: steps.step === "browser"; text: T.of("Open this address to continue:") }
            Rectangle {
                visible: steps.step === "code"
                anchors.horizontalCenter: parent.horizontalCenter
                width: code.implicitWidth + 40
                height: code.implicitHeight + 24
                radius: 12
                color: Theme.card
                Txt { id: code; anchors.centerIn: parent; text: SignIn.words; font.pixelSize: 30; font.weight: Font.Bold; font.letterSpacing: 2; wrapMode: Text.NoWrap }
            }
            QrItem {
                visible: steps.step === "qr"
                anchors.horizontalCenter: parent.horizontalCenter
                width: Math.min(300, parent.width)
                height: width
                text: visible ? SignIn.words : ""
            }
            // A code too long to draw is shown as it is, like an address.
            Words {
                visible: ["working", "input", "browser", "failed"].indexOf(steps.step) >= 0
                text: SignIn.words
                wrapMode: steps.step === "browser" ? Text.WrapAnywhere : Text.Wrap
                font.pixelSize: steps.step === "browser" ? Theme.small : Theme.fontSize
            }
            Words {
                visible: steps.step === "qr"
                text: SignIn.network === "telegram"
                    ? T.of("In Telegram on your phone open Settings, Devices, Link desktop device and scan this code.")
                    : T.of("In WhatsApp open Linked devices, choose Link a device and scan this code.")
            }
            Words {
                visible: steps.step === "code"
                text: SignIn.android
                    ? T.of("WhatsApp for Android runs on this device: open it and paste the code, or let Confluence type it.")
                    : T.of("In WhatsApp open Linked devices, choose Link a device, then Link with phone number, and type this code.")
            }
            Group {
                visible: steps.step === "input"
                Field {
                    id: answer
                    objectName: "answer"
                    label: SignIn.secret ? T.of("Password") : T.of("Code")
                    secret: SignIn.secret
                    last: true
                    onAccepted: send.clicked()
                    onVisibleChanged: {
                        clear();
                        if (visible)
                            forceActiveFocus();
                    }
                }
            }
            TextButton {
                id: send
                visible: steps.step === "input"
                anchors.horizontalCenter: parent.horizontalCenter
                suggested: true
                enabled: answer.text !== ""
                text: T.of("Continue")
                onClicked: {
                    const text = answer.text;
                    answer.clear();
                    SignIn.answer(text);
                }
            }
            TextButton {
                visible: steps.step === "browser"
                anchors.horizontalCenter: parent.horizontalCenter
                suggested: true
                text: T.of("Open in browser")
                onClicked: App.openAddress(SignIn.words)
            }
            TextButton {
                visible: steps.step === "code" && SignIn.android
                anchors.horizontalCenter: parent.horizontalCenter
                suggested: true
                text: T.of("Open WhatsApp for Android")
                onClicked: SignIn.openAndroid()
            }
            TextButton {
                visible: steps.step === "code" && SignIn.android
                anchors.horizontalCenter: parent.horizontalCenter
                enabled: !SignIn.typing
                text: T.of("Type it for me")
                onClicked: SignIn.typeInAndroid()
            }
        }
    }
}
