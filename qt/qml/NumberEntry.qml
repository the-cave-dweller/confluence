// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
import QtQuick
import Confluence

// Asks for a phone number: the field, what one looks like and the button that
// goes on with it, once there is enough of it.
Column {
    id: entry
    property alias text: number.text
    property bool suggested: true
    // `digits`: the number without anything else, its country first.
    signal given(string digits)

    function take() { number.forceActiveFocus(); }
    function go() {
        if (PhoneNumber.isEnough(number.text))
            given(PhoneNumber.digits(number.text));
    }

    width: parent ? parent.width : 0
    spacing: 12
    Column {
        width: parent.width
        spacing: 6
        Group {
            Field {
                id: number
                objectName: "phone-number"
                label: T.of("Phone number with country code")
                prefix: PhoneNumber.prefix(text)
                last: true
                inputMethodHints: Qt.ImhDialableCharactersOnly
                onAccepted: entry.go()
            }
        }
        Txt { width: parent.width; text: T.of("Example: +34 612 345 678"); color: Theme.dim; font.pixelSize: Theme.small; horizontalAlignment: Text.AlignHCenter }
    }
    TextButton {
        objectName: "get-code"
        anchors.horizontalCenter: parent.horizontalCenter
        suggested: entry.suggested
        enabled: PhoneNumber.isEnough(number.text)
        text: T.of("Get code")
        onClicked: entry.go()
    }
}
