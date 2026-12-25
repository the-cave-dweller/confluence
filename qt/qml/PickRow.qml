// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
import QtQuick
import Confluence

// A setting with a few values to choose from. One that would delete files at
// once asks first.
ValueRow {
    property string setting
    property var line: Preferences.rows[setting]

    objectName: setting
    visible: line !== undefined
    subtitle: line?.note || (below ? chosenTitle : "")
    greyed: line?.greyed ?? false
    ways: line?.ways ?? []
    value: line?.value
    onChosen: value => {
        const question = Preferences.question(setting, value);
        if (question.title)
            Ui.ask(question.title, question.text, T.of("Delete"), true, () => Settings.set(setting, value));
        else
            Settings.set(setting, value);
    }
}
