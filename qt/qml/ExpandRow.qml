// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
import QtQuick
import Confluence

// A line of a group with more lines in it, that a tap shows and hides.
Column {
    id: expander
    property string title
    property string subtitle
    // The name tests find its line by.
    property string name
    property bool open: false
    // What stands before its title, and beside the arrow.
    property Component lead
    property Component ends
    default property alias rows: inner.data
    readonly property bool last: parent?.tail === expander

    width: parent ? parent.width : 0
    ActionRow {
        id: head
        objectName: expander.name
        title: expander.title
        subtitle: expander.subtitle
        lead: expander.lead
        tappable: true
        last: !expander.open
        Accessible.expandable: true
        Accessible.expanded: expander.open
        onClicked: expander.open = !expander.open
        Loader { sourceComponent: expander.ends; anchors.verticalCenter: parent.verticalCenter }
        Item {
            width: 28
            height: 44
            Icon {
                anchors.centerIn: parent
                name: "down"
                size: 18
                color: Theme.dim
                rotation: expander.open ? 180 : 0
                Behavior on rotation { NumberAnimation { duration: Motion.quick } }
            }
        }
    }
    Item {
        width: parent.width
        height: expander.open ? inner.height : 0
        visible: expander.open || height > 0
        clip: true
        Behavior on height { NumberAnimation { duration: Motion.quick; easing.type: Easing.OutCubic } }
        Rows { id: inner }
    }
    Rectangle {
        visible: !expander.last
        x: 12
        width: parent.width - 24
        height: 1
        color: Theme.line
    }
}
