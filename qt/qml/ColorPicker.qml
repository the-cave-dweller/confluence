// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
import QtQuick
import QtQuick.Templates as Base
import Confluence

// Chooses a colour: ready ones, three sliders and its code. It fits a phone,
// which the dialogs of the desktop do not.
Base.Popup {
    id: picker
    property string title
    property var done
    property real hue: 0
    property real saturation: 0
    property real brightness: 0
    readonly property color color: Qt.hsva(hue, saturation, brightness, 1)

    function start(name, from, then) {
        title = name;
        done = then;
        take(Qt.color(from));
        open();
    }
    function take(c) {
        // A grey has no hue: the one that was stays.
        if (c.hsvHue >= 0)
            hue = c.hsvHue;
        saturation = c.hsvSaturation;
        brightness = c.hsvValue;
    }

    parent: Base.Overlay.overlay
    modal: true
    focus: true
    padding: 18
    closePolicy: Base.Popup.CloseOnEscape
    width: Math.min(380, (parent?.width ?? 0) - 24)
    height: Math.min(column.height + 36, (parent?.height ?? 0) - 24)
    x: Math.round(((parent?.width ?? 0) - width) / 2)
    y: Math.round(((parent?.height ?? 0) - height) / 2)
    Base.Overlay.modal: Rectangle { color: "#80000000" }
    background: Rectangle { color: Theme.window; radius: 14; border.width: 1; border.color: Theme.line }

    component Channel: Base.Slider {
        id: slider
        property string label
        property Gradient ramp: Gradient { orientation: Gradient.Horizontal }
        width: parent.width
        height: 44
        from: 0
        to: 1
        Accessible.name: label
        background: Rectangle {
            anchors { left: parent.left; right: parent.right; verticalCenter: parent.verticalCenter }
            height: 18
            radius: 9
            gradient: slider.ramp
            border.width: 1
            border.color: Theme.line
        }
        handle: Rectangle {
            x: slider.visualPosition * (slider.width - width)
            anchors.verticalCenter: parent.verticalCenter
            width: 28
            height: 28
            radius: 14
            color: "#ffffff"
            border.width: slider.visualFocus ? 3 : 1
            border.color: slider.visualFocus ? Theme.accent : "#60000000"
        }
    }

    contentItem: Flickable {
        contentHeight: column.height
        clip: true
        boundsBehavior: Flickable.StopAtBounds
        Column {
            id: column
            width: parent.width
            spacing: 8
            Txt { width: parent.width; text: picker.title; font.weight: Font.DemiBold; font.pixelSize: Theme.fontSize + 2; horizontalAlignment: Text.AlignHCenter }
            Grid {
                id: ready
                columns: 7
                anchors.horizontalCenter: parent.horizontalCenter
                Repeater {
                    model: ["#1c71d8", "#0d9488", "#26a269", "#e5a50a", "#e66100", "#c01c28", "#e01b6a", "#9141ac", "#986a44", "#5e5c64", "#dbeafe", "#dcf8c6", "#ffffff", "#17171a"]
                    Base.AbstractButton {
                        id: swatch
                        required property string modelData
                        width: Math.min(46, column.width / 7)
                        height: 44
                        Accessible.name: modelData
                        contentItem: Item {
                            Rectangle {
                                anchors.centerIn: parent
                                width: 32
                                height: 32
                                radius: 16
                                color: swatch.modelData
                                border.width: String(picker.color) === swatch.modelData ? 3 : 1
                                border.color: String(picker.color) === swatch.modelData ? Theme.accentText : Theme.line
                            }
                        }
                        onClicked: picker.take(Qt.color(modelData))
                    }
                }
            }
            Channel {
                label: T.of("Hue")
                value: picker.hue
                onMoved: picker.hue = value
                ramp: Gradient {
                    orientation: Gradient.Horizontal
                    GradientStop { position: 0; color: "#ff0000" }
                    GradientStop { position: 1 / 6; color: "#ffff00" }
                    GradientStop { position: 2 / 6; color: "#00ff00" }
                    GradientStop { position: 3 / 6; color: "#00ffff" }
                    GradientStop { position: 4 / 6; color: "#0000ff" }
                    GradientStop { position: 5 / 6; color: "#ff00ff" }
                    GradientStop { position: 1; color: "#ff0000" }
                }
            }
            Channel {
                label: T.of("Saturation")
                value: picker.saturation
                onMoved: picker.saturation = value
                ramp: Gradient {
                    orientation: Gradient.Horizontal
                    GradientStop { position: 0; color: Qt.hsva(picker.hue, 0, Math.max(0.3, picker.brightness), 1) }
                    GradientStop { position: 1; color: Qt.hsva(picker.hue, 1, Math.max(0.3, picker.brightness), 1) }
                }
            }
            Channel {
                label: T.of("Brightness")
                value: picker.brightness
                onMoved: picker.brightness = value
                ramp: Gradient {
                    orientation: Gradient.Horizontal
                    GradientStop { position: 0; color: "#000000" }
                    GradientStop { position: 1; color: Qt.hsva(picker.hue, picker.saturation, 1, 1) }
                }
            }
            Row {
                width: parent.width
                spacing: 12
                Rectangle { width: 60; height: 60; radius: 12; color: picker.color; border.width: 1; border.color: Theme.line }
                Rectangle {
                    width: parent.width - 72
                    height: 60
                    radius: 12
                    color: Theme.card
                    Field {
                        id: code
                        label: T.of("Colour code")
                        last: true
                        maximumLength: 7
                        inputMethodHints: Qt.ImhNoPredictiveText | Qt.ImhPreferLowercase
                        text: String(picker.color)
                        onTextEdited: {
                            const typed = text.startsWith("#") ? text : "#" + text;
                            if (/^#[0-9a-fA-F]{6}$/.test(typed))
                                picker.take(Qt.color(typed));
                        }
                        // Typing breaks the binding; this keeps it in step.
                        Connections {
                            target: picker
                            function onColorChanged() {
                                if (!code.activeFocus)
                                    code.text = String(picker.color);
                            }
                        }
                    }
                }
            }
            Row {
                width: parent.width
                spacing: 12
                topPadding: 6
                TextButton { objectName: "color-cancel"; width: (parent.width - 12) / 2; text: T.of("Cancel"); onClicked: picker.close() }
                TextButton {
                    width: (parent.width - 12) / 2
                    text: T.of("Done")
                    suggested: true
                    onClicked: {
                        const chosen = String(picker.color);
                        picker.close();
                        picker.done(chosen);
                    }
                }
            }
        }
    }
}
