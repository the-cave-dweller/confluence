// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
import QtQuick
import Confluence

Scroller {
    Group {
        visible: Preferences.rows["service.background"] !== undefined
        title: T.of("Background")
        SwitchRow { setting: "service.background"; title: T.of("Stay connected with the window closed"); about: T.of("Needed to be notified of new messages") }
        SwitchRow { setting: "service.autostart"; title: T.of("Start when the session starts") }
    }
    Group {
        title: T.of("Calls")
        PickRow { setting: "calls.camera"; title: T.of("Camera for video calls"); below: true }
    }
    Group {
        title: T.of("Writing")
        PickRow { setting: "composer.enter_sends"; title: T.of("Enter sends the message") }
    }
    // Where another page takes the place of this one right away, nobody needs
    // to know them.
    Timer {
        interval: 150
        running: true
        onTriggered: Preferences.lookForCameras()
    }
}
