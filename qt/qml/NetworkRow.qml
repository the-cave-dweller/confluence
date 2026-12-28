// SPDX-License-Identifier: MIT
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
