// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
import QtQuick
import Confluence

// A network to choose, with its disc.
ActionRow {
    id: row
    property string sign
    property color shade

    arrow: true
    height: Math.max(64, implicitHeight)
    lead: Component { NetworkCircle { name: row.sign; color: row.shade } }
}
