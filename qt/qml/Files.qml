// SPDX-License-Identifier: MIT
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
