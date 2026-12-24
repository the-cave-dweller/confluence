// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
import QtQuick

// The file dialogs, made the first time one is needed.
Loader {
    id: files
    active: false
    source: "FileDialogs.qml"
    function start(kind, options, done) {
        active = true;
        item.start(kind, options ?? {}, done);
    }
}
