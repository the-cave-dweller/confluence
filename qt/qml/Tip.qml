// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
import QtQuick
import QtQuick.Templates as Base
import Confluence

// Names a button of only an icon for whoever has a mouse.
Base.ToolTip {
    id: tip
    y: parent ? parent.height + 2 : 0
    x: parent ? Math.round((parent.width - width) / 2) : 0
    margins: 6
    padding: 6
    delay: 600
    implicitWidth: contentItem.implicitWidth + 2 * padding
    implicitHeight: contentItem.implicitHeight + 2 * padding
    contentItem: Txt { objectName: "tip"; text: tip.text; font.pixelSize: Theme.small; wrapMode: Text.NoWrap; color: Theme.window }
    background: Rectangle { radius: 6; color: Theme.text }
}
