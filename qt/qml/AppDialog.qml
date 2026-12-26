// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
import QtQuick
import QtQuick.Templates as Base
import Confluence

// A screen over the window: all of it on a phone, a card on a desktop. One that
// is `snug` is only as high as what it has, and lies at the foot of a phone.
Base.Popup {
    id: dialog
    property string title
    property int wide: 460
    property int tall: 640
    // Shown when there is somewhere to go back to inside the dialog.
    property bool canGoBack: false
    property Component actions
    property bool snug: false
    // How high what is in it would be with all the room there is.
    property real within: 0
    // How high what it has at its foot is, for short notes to stay above it.
    property int foot: 0
    readonly property bool narrow: parent && parent.width < 700
    default property alias body: body.data
    signal goBack()
    onAboutToShow: Ui.cover(contentItem)
    onAboutToHide: Ui.uncover(contentItem)

    parent: Base.Overlay.overlay
    modal: true
    focus: true
    padding: 0
    closePolicy: Base.Popup.CloseOnEscape
    width: !parent ? 0 : narrow ? parent.width : Math.min(wide, parent.width - 48)
    height: !parent ? 0 : snug ? Math.min(52 + within, parent.height - (narrow ? 0 : 48)) : narrow ? parent.height : Math.min(tall, parent.height - 48)
    x: parent ? Math.round((parent.width - width) / 2) : 0
    y: !parent ? 0 : narrow ? parent.height - height : Math.round((parent.height - height) / 2)
    Behavior on height {
        enabled: dialog.snug && dialog.opened
        NumberAnimation { duration: Motion.quick; easing.type: Easing.OutCubic }
    }
    enter: Transition {
        NumberAnimation { property: "opacity"; from: 0; to: 1; duration: Motion.normal }
    }
    exit: Transition {
        NumberAnimation { property: "opacity"; from: 1; to: 0; duration: Motion.quick }
    }
    Base.Overlay.modal: Rectangle { color: "#80000000" }
    background: Rectangle {
        color: Theme.window
        radius: dialog.narrow ? 0 : 14
        // As a sheet, it goes on under the edge of the window.
        topLeftRadius: dialog.snug ? 14 : radius
        topRightRadius: dialog.snug ? 14 : radius
        border.width: dialog.narrow ? 0 : 1
        border.color: Theme.line
    }
    contentItem: Item {
        readonly property int foot: dialog.foot
        Item {
            id: header
            width: parent.width
            height: 52
            IconButton {
                objectName: "dialog-back"
                x: 4
                anchors.verticalCenter: parent.verticalCenter
                visible: dialog.canGoBack || (dialog.narrow && !dialog.snug)
                name: "back"
                text: T.of("Back")
                onClicked: dialog.canGoBack ? dialog.goBack() : dialog.close()
            }
            Txt {
                anchors.centerIn: parent
                width: Math.min(implicitWidth, parent.width - 2 * Math.max(56, ends.width + 8))
                text: dialog.title
                font.weight: Font.DemiBold
                font.pixelSize: Theme.fontSize + 2
                elide: Text.ElideRight
                wrapMode: Text.NoWrap
            }
            Row {
                id: ends
                anchors { right: parent.right; rightMargin: 4; verticalCenter: parent.verticalCenter }
                Loader { sourceComponent: dialog.actions }
                IconButton {
                    objectName: "dialog-close"
                    visible: !dialog.narrow || dialog.snug
                    name: "close"
                    text: T.of("Close")
                    onClicked: dialog.close()
                }
            }
        }
        Item {
            id: body
            anchors { top: header.bottom; left: parent.left; right: parent.right; bottom: parent.bottom }
        }
    }
}
