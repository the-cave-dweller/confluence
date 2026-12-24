// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
import QtQuick
import Confluence

// The switch of the sync that holds the stickers of the networks alike.
ActionRow {
    id: row
    title: T.of("Keep all networks alike")
    subtitle: Library.syncText
    tappable: true
    Accessible.role: Accessible.CheckBox
    Accessible.checked: toggle.on
    onClicked: {
        if (Library.syncOn)
            Library.setSync(false);
        else
            Ui.ask(T.of("Keep all networks alike?"), Library.syncPlan, T.of("Synchronise"), false, () => Library.setSync(true));
    }
    Toggle {
        id: toggle
        objectName: "sync-toggle"
        on: Library.syncOn
        focusPolicy: Qt.NoFocus
        Accessible.ignored: true
        onClicked: row.clicked()
    }
}
