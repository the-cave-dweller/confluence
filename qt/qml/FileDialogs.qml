// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
import QtQuick
import QtQuick.Dialogs

Item {
    id: dialogs
    property var done

    function start(kind, options, then) {
        done = then;
        if (kind === "folder") {
            folder.open();
            return;
        }
        file.fileMode = kind === "save" ? FileDialog.SaveFile : kind === "several" ? FileDialog.OpenFiles : FileDialog.OpenFile;
        file.nameFilters = options.filters ?? [];
        if (kind === "save")
            file.selectedFile = file.currentFolder + "/" + options.name;
        file.open();
    }

    function close() {
        file.close();
        folder.close();
    }

    FileDialog {
        id: file
        onAccepted: dialogs.done(fileMode === FileDialog.OpenFiles ? selectedFiles : [selectedFile])
    }
    FolderDialog {
        id: folder
        onAccepted: dialogs.done([selectedFolder])
    }
}
