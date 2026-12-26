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
    // What was typed is still there on coming back to a page.
    property string number: ""
    property string email: ""
    property string server: "matrix.org"
    property string user: ""
    property string apiId: ""
    property string apiHash: ""

    title: page === "networks" ? T.of("What do you want to add?") : page === "progress" ? T.of("Add account")
        : SignIn.networks.find(network => page.startsWith(network.id))?.name ?? ""
    wide: 440
    snug: true
    within: shown.item?.contentHeight ?? 0
    canGoBack: trail.length > 0 && !(page === "progress" && SignIn.step === "done")
    // Also from outside, to link an account of that network.
    function go(next) {
        trail = trail.concat([page]);
        page = next;
    }
    onGoBack: {
        const behind = trail[trail.length - 1];
        trail = trail.slice(0, -1);
        page = behind;
    }
    // Leaving the steps gives the link up.
    onPageChanged: {
        if (page !== "progress")
            SignIn.leave();
    }
    function begin(start, android) {
        SignIn.begin(start, !!android);
        go("progress");
    }
    onOpened: SignIn.prepare()
    onClosed: {
        const locked = SignIn.takeLocked();
        SignIn.leave();
        // Its old messages wait for a key.
        if (locked)
            Ui.unlock(locked);
    }
    Connections {
        target: SignIn
        function onOver() { dialog.close(); }
    }

    Loader {
        id: shown
        anchors.fill: parent
        sourceComponent: ({ networks: networks, matrix: matrix, beeper: beeper, whatsapp: whatsapp, "whatsapp-android": android, telegram: telegram, progress: progress })[dialog.page]
    }

    component Page: Scroller {
        most: 420
        spacing: 18
    }
    component Middle: TextButton { anchors.horizontalCenter: parent.horizontalCenter }

    Component {
        id: networks
        Page {
            Group {
                Repeater {
                    model: SignIn.networks
                    NetworkRow {
                        required property var modelData
                        objectName: "net-" + modelData.id
                        title: modelData.name
                        subtitle: modelData.help
                        sign: modelData.icon
                        shade: modelData.color
                        onClicked: dialog.go(modelData.id)
                    }
                }
                NetworkRow { objectName: "net-demo"; visible: SignIn.demo; sign: "flask"; shade: "#5e5c64"; title: T.of("Demo"); subtitle: T.of("Offline sample account"); onClicked: dialog.begin({ kind: "demo" }) }
            }
        }
    }

    // The two ways that WhatsApp and Telegram have. On a phone the number comes
    // first: it cannot take a picture of its own screen.
    component TwoWays: Item {
        id: ways
        property string scan
        signal scanned()
        signal given(string digits)
        readonly property Item first: dialog.narrow ? typed : scanning
        readonly property Item second: dialog.narrow ? scanning : typed

        width: parent ? parent.width : 0
        height: first.height + between.height + second.height + 2 * 18
        Column {
            id: scanning
            y: dialog.narrow ? between.y + between.height + 18 : 0
            width: parent.width
            Middle { objectName: "scan"; suggested: !dialog.narrow; text: ways.scan; onClicked: ways.scanned() }
        }
        Txt {
            id: between
            y: ways.first.height + 18
            width: parent.width
            text: dialog.narrow ? T.of("Do you have another device?") : T.of("Or with your phone number:")
            color: Theme.dim
            horizontalAlignment: Text.AlignHCenter
        }
        NumberEntry {
            id: typed
            y: dialog.narrow ? 0 : between.y + between.height + 18
            suggested: dialog.narrow
            text: dialog.number
            onTextChanged: dialog.number = text
            onGiven: digits => ways.given(digits)
            Component.onCompleted: if (dialog.narrow) take()
        }
    }

    Component {
        id: whatsapp
        Page {
            NetworkHead { of: "whatsapp" }
            // Where it is on this very device, that way before all others.
            Group {
                visible: SignIn.androidHere
                NetworkRow {
                    objectName: "wa-android"
                    readonly property var about: SignIn.networks[0]
                    sign: about.icon
                    shade: about.color
                    title: T.of("Link from Android on this device")
                    subtitle: T.of("Uses WhatsApp inside Waydroid or Andromeda")
                    onClicked: dialog.go("whatsapp-android")
                }
            }
            TwoWays {
                scan: T.of("Link with a QR code")
                onScanned: dialog.begin({ kind: "whatsapp_qr" })
                onGiven: digits => dialog.begin({ kind: "whatsapp_code", phone: digits })
            }
        }
    }

    Component {
        id: android
        Page {
            NetworkHead { of: "whatsapp"; help: T.of("Uses WhatsApp inside Waydroid or Andromeda") }
            NumberEntry {
                text: dialog.number
                onTextChanged: dialog.number = text
                onGiven: digits => dialog.begin({ kind: "whatsapp_code", phone: digits }, true)
                Component.onCompleted: take()
            }
        }
    }

    Component {
        id: telegram
        Page {
            id: telegramPage
            // The pair typed, or nothing for the daemon to use the one it has.
            function withPair(start) {
                if (SignIn.askTelegram) {
                    const id = parseInt(dialog.apiId.trim());
                    if (id > 0)
                        start.api_id = id;
                    start.api_hash = dialog.apiHash.trim();
                }
                return start;
            }
            NetworkHead { of: "telegram" }
            Column {
                visible: SignIn.askTelegram
                width: parent.width
                spacing: 12
                Group {
                    ExpandRow {
                        name: "tg-credentials"
                        open: true
                        title: T.of("API credentials")
                        // They are asked for once: the daemon remembers the
                        // pair that worked.
                        subtitle: T.of("Needed the first time")
                        Field { label: T.of("API ID"); digits: true; text: dialog.apiId; onTextChanged: dialog.apiId = text }
                        Field { label: T.of("API hash"); last: true; inputMethodHints: Qt.ImhNoAutoUppercase | Qt.ImhNoPredictiveText; text: dialog.apiHash; onTextChanged: dialog.apiHash = text }
                    }
                }
                Txt {
                    width: parent.width
                    color: Theme.dim
                    font.pixelSize: Theme.small
                    horizontalAlignment: Text.AlignHCenter
                    text: T.of("Telegram asks every program for its own credentials. Get yours at my.telegram.org, under API development tools.")
                }
            }
            TwoWays {
                scan: T.of("Sign in with a QR code")
                onScanned: dialog.begin(telegramPage.withPair({ kind: "telegram_qr" }))
                onGiven: digits => dialog.begin(telegramPage.withPair({ kind: "telegram", phone: "+" + digits }))
            }
        }
    }

    Component {
        id: beeper
        Page {
            id: beeperPage
            readonly property bool ready: dialog.email.includes("@")
            function go() {
                if (ready)
                    dialog.begin({ kind: "beeper", email: dialog.email.trim() });
            }
            NetworkHead { of: "beeper" }
            Group {
                Field {
                    objectName: "email"
                    label: T.of("E-mail")
                    last: true
                    inputMethodHints: Qt.ImhEmailCharactersOnly | Qt.ImhNoAutoUppercase
                    text: dialog.email
                    onTextChanged: dialog.email = text
                    onAccepted: beeperPage.go()
                    Component.onCompleted: forceActiveFocus()
                }
            }
            Middle { objectName: "send-code"; suggested: true; enabled: beeperPage.ready; text: T.of("Send code"); onClicked: beeperPage.go() }
        }
    }

    Component {
        id: matrix
        Page {
            id: matrixPage
            readonly property string server: dialog.server.trim()
            readonly property bool ready: server !== "" && dialog.user.trim() !== "" && password.text !== ""
            function go() {
                if (!ready)
                    return;
                const start = { kind: "matrix_password", homeserver: server, user: dialog.user.trim(), password: password.text };
                // Not kept on screen longer than needed.
                password.clear();
                dialog.begin(start);
            }
            NetworkHead { of: "matrix" }
            Group {
                // Most have theirs there, and need not see that there are
                // others.
                ExpandRow {
                    name: "homeserver"
                    title: T.of("Homeserver")
                    subtitle: matrixPage.server
                    Field { objectName: "homeserver-address"; label: T.of("Homeserver"); last: true; inputMethodHints: Qt.ImhUrlCharactersOnly | Qt.ImhNoAutoUppercase; text: dialog.server; onTextChanged: dialog.server = text }
                }
            }
            Middle { objectName: "matrix-browser"; suggested: true; enabled: matrixPage.server !== ""; text: T.of("Sign in with the browser"); onClicked: dialog.begin({ kind: "matrix_sso", homeserver: matrixPage.server }) }
            Group {
                Field { objectName: "matrix-user"; label: T.of("User"); inputMethodHints: Qt.ImhNoAutoUppercase | Qt.ImhNoPredictiveText; text: dialog.user; onTextChanged: dialog.user = text }
                Field { id: password; objectName: "matrix-password"; label: T.of("Password"); secret: true; last: true; onAccepted: matrixPage.go() }
            }
            Middle { objectName: "matrix-go"; enabled: matrixPage.ready; text: T.of("Sign in"); onClicked: matrixPage.go() }
        }
    }

    Component {
        id: progress
        LinkProgress {
            narrow: dialog.narrow
            onElsewhere: {
                dialog.trail = SignIn.network ? ["networks"] : [];
                dialog.page = SignIn.network || "networks";
            }
        }
    }
}
