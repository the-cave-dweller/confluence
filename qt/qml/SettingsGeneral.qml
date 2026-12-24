// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
import QtQuick
import Confluence

Scroller {
    Group {
        title: T.of("Background")
        SwitchRow { setting: "service.background"; title: T.of("Stay connected with the window closed"); about: T.of("Needed to be notified of new messages") }
        SwitchRow { setting: "service.autostart"; title: T.of("Start when the session starts") }
    }
}
