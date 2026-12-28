// SPDX-License-Identifier: MIT
import QtQuick

// The other button of a mouse. A finger has no buttons, and each of its taps
// would count as this one: it holds instead.
TapHandler {
    acceptedDevices: PointerDevice.Mouse | PointerDevice.TouchPad
    acceptedButtons: Qt.RightButton
}
