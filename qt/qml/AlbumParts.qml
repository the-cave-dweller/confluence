// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
import QtQuick
import Confluence

// The parts of an album: its pictures side by side, and its files one under the
// other. To them it is what a bubble is to its attachment.
Column {
    id: album
    required property var holder
    readonly property var parts: holder.parts
    readonly property var looks: parts.filter(part => holder.isPicture(part))
    readonly property var files: parts.filter(part => !holder.isPicture(part))
    // One picture among files is as large as any.
    readonly property bool several: looks.length > 1
    readonly property int own: Math.min(holder.room, Ui.host?.narrow ?? true ? 260 : 320)
    readonly property var places: Chat.grid(several ? looks.length : 0, width, own)
    // Files stand in line with what is written.
    readonly property int inset: holder.pad - holder.edge
    readonly property int widest: {
        let most = several ? own : tiles.count > 0 ? tiles.itemAt(0)?.width ?? 0 : 0;
        for (let i = 0; i < rows.count; ++i)
            most = Math.max(most, (rows.itemAt(i)?.width ?? 0) + 2 * inset);
        return most;
    }

    readonly property color ink: holder.ink
    readonly property color accent: holder.accent
    readonly property color dim: holder.dim
    readonly property color failed: holder.failed
    readonly property int px: holder.px
    readonly property int smallPx: holder.smallPx
    readonly property int room: holder.inside
    readonly property var list: null
    function openMenu(position, part) { holder.openMenu(mapToItem(holder, position), part); }
    // The part at a point of it, if there is one.
    function partAt(point): string {
        for (const all of [tiles, rows])
            for (let i = 0; i < all.count; ++i) {
                const item = all.itemAt(i);
                if (item?.contains(mapToItem(item, point)))
                    return item.message.message;
            }
        return "";
    }

    objectName: "album"
    width: widest
    spacing: 4
    Accessible.role: Accessible.Grouping
    Accessible.name: T.fill("Album, {} items", parts.length)

    Item {
        id: grid
        visible: album.looks.length > 0
        width: album.width
        height: album.several ? album.places.height : tiles.count > 0 ? tiles.itemAt(0)?.height ?? 0 : 0
        Repeater {
            id: tiles
            // The rest of them has no place.
            model: Math.min(album.looks.length, 6)
            MediaTile {
                required property int index
                // One that is being taken away is still asked for a moment.
                message: album.looks[index] ?? album.holder.message
                holder: album
                cell: album.places.cells[index] ?? null
                small: cell !== null && cell.w * 3 < album.width
                lifted: small && stamp.visible && cell.y + cell.h === grid.height
                x: cell?.x ?? 0
                y: cell?.y ?? 0
            }
        }
        StampPill {
            id: stamp
            visible: album.holder.stampOnPicture
            anchors { right: parent.right; bottom: parent.bottom; margins: 6 }
            message: album.holder.message
            px: Math.min(album.smallPx, 15)
        }
    }
    Repeater {
        id: rows
        model: album.files.length
        Loader {
            id: place
            required property int index
            readonly property var message: album.files[index] ?? album.holder.message
            x: album.inset
            sourceComponent: message.kind === "voice" || message.kind === "audio" ? sound : file
            Component { id: sound; VoiceNote { message: place.message; holder: album; stamped: false } }
            Component { id: file; FileRow { message: place.message; holder: album } }
        }
    }
}
