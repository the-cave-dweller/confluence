// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
import QtQuick
import QtQuick.Templates as Base
import Confluence

// A text that can be changed where it stands: a name in the middle of its
// place, or one that goes on in `several` lines and can be marked to be copied.
Item {
    id: line
    property string text
    // What its pencil is for, and whether it is there.
    property string change
    property bool offered: false
    // What was written is on its way.
    property bool busy: false
    property bool several: false
    // The names tests find its parts by.
    property string name
    readonly property alias open: field.active
    signal written(string text)

    width: parent ? parent.width : 0
    height: open ? field.height : Math.max(value.height, pencil.visible && !several ? pencil.height : 0)
    // The right to change it went while it was being written.
    onOfferedChanged: if (!offered && open) leave()
    function write() {
        if (busy || !offered)
            return;
        field.active = true;
        field.item.begin(text);
    }
    function leave() {
        field.active = false;
        if (offered)
            pencil.forceActiveFocus();
    }
    function accept() {
        // What a keyboard on the screen is still making of it.
        Qt.inputMethod.commit();
        const now = field.item.now;
        leave();
        written(now);
    }
    // Escape and Back leave only this, and not what it is in.
    function leaves(event) { return event.key === Qt.Key_Escape || event.key === Qt.Key_Back; }
    component Frame: Rectangle {
        property Item of
        radius: 12
        color: Theme.window
        border.width: 1
        border.color: of?.activeFocus ? Theme.accent : Theme.line
    }
    component Answer: TextButton { Keys.onShortcutOverride: event => event.accepted = line.leaves(event) }

    Loader {
        id: value
        visible: !line.open
        sourceComponent: line.several ? words : title
    }
    Component {
        id: title
        Txt {
            readonly property int beside: line.offered || line.busy ? pencil.width : 0
            objectName: line.name
            x: Math.round((line.width - width - beside) / 2)
            y: pencil.visible ? Math.max(0, Math.round((pencil.height - height) / 2)) : 0
            width: Math.min(Math.ceil(implicitWidth), line.width - beside)
            text: line.text
            font.pixelSize: Theme.fontSize + 6
            font.weight: Font.Bold
            horizontalAlignment: Text.AlignHCenter
        }
    }
    Component {
        id: words
        CopyText {
            objectName: line.name
            width: line.width - (line.offered || line.busy ? pencil.width : 0)
            text: line.text
        }
    }
    IconButton {
        id: pencil
        objectName: line.name + "-change"
        visible: !line.open && (line.offered || line.busy)
        x: line.several ? line.width - width + 10 : (value.item?.x ?? 0) + (value.item?.width ?? 0)
        y: line.several ? Math.round((value.height - height) / 2) : Math.max(0, Math.round((value.height - height) / 2))
        name: line.busy ? "" : "edit"
        size: 18
        text: line.change
        onClicked: line.write()
        Spinner { visible: line.busy; anchors.centerIn: parent; size: 16 }
    }

    Loader {
        id: field
        active: false
        visible: active
        width: line.width
        sourceComponent: Column {
            readonly property string now: (line.several ? area : entry).text
            function begin(text) {
                const to = line.several ? area : entry;
                to.text = text;
                to.forceActiveFocus();
                to.cursorPosition = to.length;
            }
            spacing: 8
            Keys.onPressed: event => {
                if (line.leaves(event)) {
                    event.accepted = true;
                    line.leave();
                }
            }
            Base.TextField {
                id: entry
                objectName: line.name + "-field"
                visible: !line.several
                width: parent.width
                height: 44
                leftPadding: 14
                rightPadding: 14
                color: Theme.text
                selectionColor: Theme.accent
                selectedTextColor: Theme.onAccent
                font.pixelSize: Theme.fontSize
                verticalAlignment: TextInput.AlignVCenter
                selectByMouse: true
                Accessible.name: line.change
                onAccepted: line.accept()
                Keys.onShortcutOverride: event => event.accepted = line.leaves(event)
                onPressAndHold: event => entryMenu.openAt(Qt.point(event.x, event.y))
                EditMenu { id: entryMenu; editor: entry }
                background: Frame { of: entry }
            }
            Flickable {
                id: page
                visible: line.several
                width: parent.width
                height: Math.max(72, Math.min(180, area.implicitHeight))
                // It never goes sideways, though a text that is put in before
                // it has its form would leave it there.
                onContentXChanged: contentX = 0
                clip: true
                boundsBehavior: Flickable.StopAtBounds
                Base.ScrollBar.vertical: Bar {}
                Frame { parent: page; anchors.fill: parent; z: -1; of: area }
                Base.TextArea.flickable: Base.TextArea {
                    id: area
                    objectName: line.name + "-field"
                    implicitHeight: contentHeight + topPadding + bottomPadding
                    leftPadding: 14
                    rightPadding: 14
                    topPadding: 10
                    bottomPadding: 10
                    color: Theme.text
                    selectionColor: Theme.accent
                    selectedTextColor: Theme.onAccent
                    font.pixelSize: Theme.fontSize
                    textFormat: TextEdit.PlainText
                    wrapMode: TextEdit.Wrap
                    selectByMouse: true
                    Accessible.name: line.change
                    // Tab goes on to the answers.
                    KeyNavigation.tab: no
                    KeyNavigation.priority: KeyNavigation.BeforeItem
                    Keys.onShortcutOverride: event => event.accepted = line.leaves(event)
                    onPressAndHold: event => areaMenu.openAt(Qt.point(event.x, event.y))
                    EditMenu { id: areaMenu; editor: area }
                }
            }
            Row {
                anchors.right: parent.right
                spacing: 8
                Answer { id: no; objectName: line.name + "-cancel"; text: T.of("Cancel"); onClicked: line.leave() }
                Answer { objectName: line.name + "-accept"; text: T.of("Accept"); suggested: true; onClicked: line.accept() }
            }
        }
    }
}
