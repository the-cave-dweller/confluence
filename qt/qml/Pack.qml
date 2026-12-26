// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
pragma Singleton
import QtQuick
import Confluence

// What the panel, the manager and the settings do alike with stickers: what can
// be imported, the entries of a menu that do, and the end of the copies.
QtObject {
    readonly property var kinds: ["webp", "png", "jpg", "jpeg", "gif", "wastickers", "zip"]
    readonly property var filters: [T.of("Pictures and sticker packs") + " (" + kinds.map(k => "*." + k + " *." + k.toUpperCase()).join(" ") + ")"]
    readonly property var ways: [
        { text: T.of("Import pictures or packs…"), icon: "import", run: () => Ui.files("several", { filters: filters }, files => Library.importFrom(files)) },
        { text: T.of("Import a folder…"), icon: "folder", run: () => Ui.files("folder", {}, files => Library.importFrom(files)) },
    ]
    function takeBack() {
        Ui.ask(T.of("Remove the copies?"),
            T.count("The copy made by the sync will be removed from the networks. The stickers stay in the library.",
                "The {} copies made by the sync will be removed from the networks. The stickers stay in the library.", Library.syncCopies),
            T.of("Remove the copies"), true, () => Library.undoSync());
    }
}
