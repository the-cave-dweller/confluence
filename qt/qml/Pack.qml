// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
pragma Singleton
import QtQuick
import Confluence

// What can be imported as stickers.
QtObject {
    readonly property var kinds: ["webp", "png", "jpg", "jpeg", "gif", "wastickers", "zip"]
    readonly property var filters: [T.of("Pictures and sticker packs") + " (" + kinds.map(k => "*." + k + " *." + k.toUpperCase()).join(" ") + ")"]
}
