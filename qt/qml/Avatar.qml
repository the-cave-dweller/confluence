// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
import QtQuick
import Confluence

// A picture in a circle, or the initials on a colour of the name's own.
Item {
    id: avatar
    property string name
    property string path
    property int size: 44
    readonly property var colors: ["#3f7fbf", "#2e8b74", "#8a5fb8", "#b8556b", "#b06a2c", "#5b7d2f", "#4b6aa8", "#9a4f94"]
    readonly property int hash: {
        let h = 0;
        for (let i = 0; i < name.length; ++i)
            h = (h * 31 + name.charCodeAt(i)) % 9973;
        return h;
    }
    // The first letter of up to two words; signs and emojis are no initials.
    readonly property string initials: name.split(/\s+/).map(w => w.replace(/^[^0-9A-Za-z\u00c0-\ud7ff]+/, "")).filter(w => w !== "")
        .slice(0, 2).map(w => w.charAt(0)).join("").toUpperCase()

    implicitWidth: size
    implicitHeight: size
    Rectangle {
        anchors.fill: parent
        radius: width / 2
        color: avatar.colors[avatar.hash % avatar.colors.length]
        visible: photo.status !== Image.Ready
        Txt {
            anchors.centerIn: parent
            text: avatar.initials
            color: "#ffffff"
            font.pixelSize: avatar.size * 0.4
            font.weight: Font.DemiBold
            wrapMode: Text.NoWrap
        }
    }
    Image {
        id: photo
        anchors.fill: parent
        source: App.picture(avatar.path, -1)
        sourceSize: Qt.size(avatar.size * Screen.devicePixelRatio, avatar.size * Screen.devicePixelRatio)
    }
}
