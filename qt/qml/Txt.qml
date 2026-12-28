// SPDX-License-Identifier: MIT
import QtQuick
import Confluence

// Text as the program writes it: never markup, whatever comes from outside.
Text {
    color: Theme.text
    font.pixelSize: Theme.fontSize
    textFormat: Text.PlainText
    wrapMode: Text.Wrap
}
