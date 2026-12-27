// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
import QtQuick
import QtQuick.Templates as Base
import Confluence

// How fast voice messages and audio files play. A tap goes to the next speed.
Base.AbstractButton {
    id: pill
    property color ink: Theme.text

    // What is drawn is lower than what a finger needs.
    implicitWidth: 40
    implicitHeight: 44
    objectName: "speed"
    text: Player.speed
    Accessible.name: T.of("Playback speed") + ", " + text
    onClicked: Player.cycleSpeed()
    background: Item {
        Rectangle {
            anchors.centerIn: parent
            width: parent.width
            height: 28
            radius: 14
            color: Qt.alpha(pill.ink, pill.pressed ? 0.24 : pill.hovered ? 0.16 : 0.1)
            border.width: pill.visualFocus ? 2 : 0
            border.color: Qt.alpha(pill.ink, 0.6)
        }
    }
    contentItem: Item {
        Txt {
            id: number
            anchors.centerIn: parent
            text: pill.text
            property bool made: false
            Component.onCompleted: made = true
            onTextChanged: if (made && pill.visible) pop.run()
            color: pill.ink
            font.pixelSize: Math.min(15, Theme.small)
            font.weight: Font.DemiBold
            font.features: ({ tnum: 1 })
            wrapMode: Text.NoWrap
        }
    }
    Pop { id: pop; target: number }
    Loader {
        active: pill.hovered
        sourceComponent: Tip { parent: pill; text: T.of("Playback speed"); visible: true }
    }
}
