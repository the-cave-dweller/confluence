// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
import QtQuick
import QtQuick.Dialogs
import Confluence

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
        file.title = options.title ?? "";
        if (kind === "save") {
            // Every time: the dialog stays in the folder it was in last.
            const place = App.keepingFolder();
            file.currentFolder = App.fileUrl(place);
            file.selectedFile = App.fileUrl(place + "/" + options.name);
        }
        file.open();
    }

    function close() {
        file.close();
        folder.close();
    }

    // The one that is open, if any: what is chosen in it so far.
    readonly property url chosen: file.visible ? file.selectedFile : ""

    FileDialog {
        id: file
        onAccepted: dialogs.done(fileMode === FileDialog.OpenFiles ? selectedFiles : [selectedFile])
    }
    FolderDialog {
        id: folder
        onAccepted: dialogs.done([selectedFolder])
    }
}
