// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
import QtQuick
import Confluence

// Any emoji, to react with.
AppDialog {
    id: dialog
    property var run
    title: T.of("More reactions")
    wide: 420
    tall: 520
    EmojiGrid {
        anchors { fill: parent; leftMargin: 10; rightMargin: 10 }
        onPicked: emoji => {
            const run = dialog.run;
            dialog.close();
            run(emoji);
        }
    }
}
