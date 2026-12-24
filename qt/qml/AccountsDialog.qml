// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
import QtQuick
import Confluence

AppDialog {
    id: dialog
    title: T.of("Accounts")
    tall: 520
    signal add()

    Scroller {
        Group {
            visible: !Accounts.empty
            Repeater {
                model: Accounts.list
                ActionRow {
                    required property var modelData
                    required property int index
                    last: index === Accounts.list.length - 1
                    name: modelData.icon
                    title: modelData.name
                    subtitle: modelData.detail
                    TextButton {
                        visible: modelData.locked
                        text: T.of("Unlock")
                        suggested: true
                        onClicked: dialog.unlock(modelData.id)
                    }
                    IconButton {
                        objectName: "remove-account"
                        name: "trash"
                        text: T.of("Remove")
                        onClicked: Ui.ask(T.of("Remove account?"), T.of("This signs the account out here and deletes its messages from this device."),
                            T.of("Remove"), true, () => Accounts.remove(modelData.id))
                    }
                }
            }
        }
        TextButton {
            anchors.horizontalCenter: parent.horizontalCenter
            text: T.of("Add account")
            name: "plus"
            onClicked: {
                dialog.close();
                dialog.add();
            }
        }
    }
    function unlock(account) {
        Ui.prompt(T.of("Unlock encrypted history"), T.of("Enter the account's recovery key to read encrypted messages on this device."),
            T.of("Recovery key"), true, T.of("Unlock"), key => Accounts.unlock(account, key));
    }
}
