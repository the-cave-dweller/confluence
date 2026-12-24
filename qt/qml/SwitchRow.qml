// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
import QtQuick
import Confluence

// A setting that is on or off. It is there when the daemon has it, and all of
// it is the switch.
ActionRow {
    id: row
    // Its name, which is that of its row too.
    property string setting
    // What it says under its title when there is nothing else to say.
    property string about
    property var line: Preferences.rows[setting]

    objectName: setting
    visible: line !== undefined
    subtitle: line?.note || about
    greyed: line?.greyed ?? false
    tappable: true
    Accessible.role: Accessible.CheckBox
    Accessible.checked: toggle.on
    onClicked: Settings.set(setting, !toggle.on)
    Toggle {
        id: toggle
        on: row.line?.on ?? false
        focusPolicy: Qt.NoFocus
        Accessible.ignored: true
        onClicked: row.clicked()
    }
}
