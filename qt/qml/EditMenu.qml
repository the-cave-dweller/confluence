// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
import QtQuick
import Confluence

// Cut, copy and paste for a field, by right click or by holding.
TapHandler {
    id: handler
    required property Item editor
    property bool secret: false
    acceptedButtons: Qt.RightButton
    onTapped: point => handler.openAt(point.position)
    function openAt(position) {
        const entries = [];
        if (editor.selectedText !== "" && !secret) {
            entries.push({ text: T.of("Cut"), icon: "cut", run: () => editor.cut() });
            entries.push({ text: T.of("Copy"), icon: "copy", run: () => editor.copy() });
        }
        if (editor.canPaste)
            entries.push({ text: T.of("Paste"), icon: "paste", run: () => editor.paste() });
        if (editor.length > 0)
            entries.push({ text: T.of("Select all"), icon: "select-all", run: () => editor.selectAll() });
        if (entries.length > 0)
            Ui.menu(editor, entries, position);
    }
}
