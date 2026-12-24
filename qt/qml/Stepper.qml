// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
import QtQuick
import Confluence

// A number with a button at each side.
Row {
    id: stepper
    property int value: 0
    property int from: 0
    property int to: 100
    property int step: 1
    property string unit
    signal chosen(int value)

    IconButton {
        objectName: "less"
        name: "minus"
        text: T.of("Less")
        enabled: stepper.value > stepper.from
        autoRepeat: true
        onClicked: stepper.chosen(Math.max(stepper.from, stepper.value - stepper.step))
    }
    Txt {
        width: 56
        height: 44
        text: stepper.value + stepper.unit
        horizontalAlignment: Text.AlignHCenter
        verticalAlignment: Text.AlignVCenter
        wrapMode: Text.NoWrap
    }
    IconButton {
        objectName: "more"
        name: "plus"
        text: T.of("More")
        enabled: stepper.value < stepper.to
        autoRepeat: true
        onClicked: stepper.chosen(Math.min(stepper.to, stepper.value + stepper.step))
    }
}
