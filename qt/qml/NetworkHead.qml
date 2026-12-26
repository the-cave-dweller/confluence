// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
import QtQuick
import Confluence

// What the page of a network begins with: its disc, its name and a word about
// how it is linked.
Column {
    id: head
    // One of `SignIn.networks`.
    property string of
    readonly property var about: SignIn.networks.find(network => network.id === of) ?? ({ name: "", help: "", icon: "", color: "transparent" })
    property string help: about.help

    width: parent ? parent.width : 0
    spacing: 6
    NetworkCircle { objectName: "head-disc"; anchors.horizontalCenter: parent.horizontalCenter; size: 72; name: head.about.icon; color: head.about.color }
    Item { width: 1; height: 1 }
    Txt {
        objectName: "head-title"
        width: parent.width
        text: head.about.name
        font.pixelSize: Theme.fontSize + 6
        font.weight: Font.Bold
        horizontalAlignment: Text.AlignHCenter
    }
    Txt { width: parent.width; text: head.help; color: Theme.dim; horizontalAlignment: Text.AlignHCenter }
}
