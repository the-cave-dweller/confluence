// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
import QtQuick
import Confluence

// Somebody in a group, on the page about it. All of it is a button where there
// is something to do with them.
ActionRow {
    id: row
    property string member
    property string face
    property string avatar
    property string mark
    property bool able: false
    property bool busy: false
    // `at`: where it was clicked, for a menu that opens there.
    signal menuWanted(var at)

    objectName: "member"
    lines: 1
    tappable: able && !busy
    // It keeps the keyboard while something is being done.
    focusPolicy: able ? Qt.StrongFocus : Qt.NoFocus
    onClicked: menuWanted(undefined)
    lead: Component { Avatar { size: 40; name: row.face; path: row.avatar } }
    TapHandler {
        enabled: row.tappable
        acceptedButtons: Qt.RightButton
        onTapped: point => row.menuWanted(point.position)
    }
    Rectangle {
        objectName: "member-mark"
        visible: row.mark !== ""
        anchors.verticalCenter: parent.verticalCenter
        width: what.implicitWidth + 14
        height: what.implicitHeight + 2
        radius: height / 2
        color: Qt.alpha(Theme.text, 0.1)
        Txt { id: what; anchors.centerIn: parent; text: row.mark; font.pixelSize: Math.round(Theme.fontSize * 0.75); wrapMode: Text.NoWrap }
    }
    Item { visible: row.busy; width: 8; height: 1 }
    Spinner { objectName: "member-busy"; visible: row.busy; anchors.verticalCenter: parent.verticalCenter; size: 16 }
    Item { width: 4; height: 1 }
}
