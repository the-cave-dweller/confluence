// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
import QtQuick
import Confluence

Scroller {
    id: page
    most: 420
    spacing: 16
    readonly property var accounts: Settings.values.accounts ?? ({})
    readonly property string mode: accounts.whatsapp ?? "none"
    property bool busy: false
    property bool allowed: false
    property bool hidden: false
    property bool checking: false
    property bool problem: false
    signal next(string tag)

    function choose(route) {
        if (!busy && (mode !== route || route === "arton")) {
            busy = true;
            Settings.chooseWhatsapp(route);
        }
    }
    function chats(shown) {
        if (busy)
            return;
        busy = true;
        Settings.chooseNativeChats(shown);
    }
    function query(action) {
        checking = true;
        permission.start(action);
    }
    function refresh() {
        allowed = false;
        if (mode === "arton") query("status");
    }
    Connections {
        target: Settings
        function onWhatsappChoice(success) {
            page.busy = false;
            page.problem = !success;
            if (success) page.refresh();
        }
    }
    Component.onCompleted: refresh()
    onModeChanged: if (!busy && permission) refresh()
    OfficialView {
        id: permission
        visible: false
        onPermission: (granted, hidden) => {
            page.checking = false;
            page.allowed = granted;
            page.hidden = hidden;
        }
    }
    NetworkHead { of: "whatsapp"; help: T.of("Only one works in Confluence at a time. The others stop here and are hidden, but stay linked.") }
    Group {
        enabled: !page.busy && !page.checking
        Repeater {
            model: [
                { route: "bridge", name: T.of("WhatsApp Web"), help: T.of("Confluence as a linked device of the WhatsApp on your phone.") },
                { route: "matrix", name: T.of("Matrix bridge"), help: T.of("The WhatsApp rooms of your Matrix server or of Beeper.") },
                { route: "arton", name: T.of("Native WhatsApp"), help: T.of("The Android app itself, inside Confluence through ARTON.") }
            ]
            ActionRow {
                id: row
                required property var modelData
                objectName: "route-" + modelData.route
                current: page.mode === modelData.route
                tappable: true
                title: modelData.name
                subtitle: modelData.help
                Accessible.checkable: true
                Accessible.checked: current
                lead: Component {
                    NetworkCircle {
                        name: row.modelData.route === "matrix" ? "confluence-matrix-symbolic" : "confluence-whatsapp-symbolic"
                        color: row.modelData.route === "matrix" ? "#3d3846" : "#26a269"
                    }
                }
                Icon { name: "check"; visible: row.current; color: Theme.accentText; anchors.verticalCenter: parent.verticalCenter }
                onClicked: page.choose(modelData.route)
            }
        }
    }
    Spinner { visible: page.busy || page.checking; anchors.horizontalCenter: parent.horizontalCenter }
    Txt { visible: page.problem; width: parent.width; text: T.of("Check the permission in ARTON and try again."); color: Theme.dim }
    TextButton {
        visible: page.mode === "arton" && !page.checking && !page.busy
        objectName: "official-open"
        anchors.horizontalCenter: parent.horizontalCenter
        text: page.allowed ? T.of("Open WhatsApp") : T.of("Request access in ARTON")
        suggested: true
        onClicked: page.allowed ? Ui.host.official("layout", "") : page.choose("arton")
    }
    Group {
        visible: page.mode === "arton"
        enabled: !page.busy && !page.checking
        title: T.of("How to use it")
        Repeater {
            model: [
                { chats: true, name: T.of("Chats in Confluence"), help: T.of("Its conversations are here with the others. You write text here; the rest is done in WhatsApp.") },
                { chats: false, name: T.of("Original interface"), help: T.of("Its conversations stay in WhatsApp. Your sticker packs can be added to it.") }
            ]
            ActionRow {
                required property var modelData
                objectName: modelData.chats ? "native-chats" : "native-original"
                current: (page.accounts.whatsapp_chats ?? false) === modelData.chats
                tappable: true
                title: modelData.name
                subtitle: modelData.help
                Accessible.checkable: true
                Accessible.checked: current
                Icon { name: "check"; visible: parent.current ?? false; color: Theme.accentText; anchors.verticalCenter: parent.verticalCenter }
                onClicked: page.chats(modelData.chats)
            }
        }
    }
    Group {
        enabled: !page.busy && !page.checking
        ActionRow { visible: page.mode === "matrix"; arrow: true; title: T.of("Link Matrix"); onClicked: page.next("matrix") }
        ActionRow { visible: page.mode === "matrix"; arrow: true; title: T.of("Link Beeper"); onClicked: page.next("beeper") }
        ActionRow { visible: page.mode === "bridge"; objectName: "route-link"; arrow: true; title: T.of("Link a device"); onClicked: page.next("whatsapp-web") }
        ActionRow {
            visible: page.mode === "arton" && page.allowed
            title: T.of("Hide the WhatsApp icon")
            subtitle: T.of("You can restore it or revoke access in ARTON → Delegated interfaces.")
            Toggle {
                anchors.verticalCenter: parent.verticalCenter
                objectName: "official-hide"
                on: page.hidden
                Accessible.name: T.of("Hide the WhatsApp icon")
                onClicked: page.query(on ? "show" : "hide")
            }
        }
        ActionRow {
            title: T.of("Manage local Matrix bridge")
            subtitle: T.of("Start mautrix-whatsapp.service only for Matrix. Remote bridges keep running.")
            Toggle {
                anchors.verticalCenter: parent.verticalCenter
                on: page.accounts.whatsapp_service ?? false
                Accessible.name: T.of("Manage local Matrix bridge")
                onClicked: Settings.set("accounts.whatsapp_service", !on)
            }
        }
    }
    TextButton {
        visible: page.mode !== "none"
        enabled: !page.busy && !page.checking
        anchors.horizontalCenter: parent.horizontalCenter
        text: T.of("Pause WhatsApp")
        onClicked: page.choose("none")
    }
}
