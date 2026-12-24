// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
import QtQuick
import Confluence

// An icon of the program, by its file name, in one colour.
Image {
    property string name
    property color color: Theme.text
    property int size: 22

    width: size
    height: size
    sourceSize: Qt.size(size * Screen.devicePixelRatio, size * Screen.devicePixelRatio)
    source: name ? "image://icon/" + name + "/" + String(color).slice(-6) : ""
    opacity: color.a
}
