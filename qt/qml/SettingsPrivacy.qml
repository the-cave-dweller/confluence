// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
import QtQuick
import Confluence

Scroller {
    Group {
        title: T.of("What others see")
        SwitchRow { setting: "privacy.read_receipts"; title: T.of("Read receipts") }
        SwitchRow { setting: "privacy.typing"; title: T.of("Typing and recording") }
        SwitchRow { setting: "privacy.played"; title: T.of("That I listened to a voice message") }
        SwitchRow { setting: "privacy.online"; title: T.of("Online while I use Confluence"); about: T.of("When off, WhatsApp may also stop telling you when others are typing") }
    }
    Group {
        visible: Preferences.rows["privacy.link_previews"] !== undefined
        title: T.of("Links")
        SwitchRow { setting: "privacy.link_previews"; title: T.of("Preview links"); about: T.of("The site learns that the link was opened") }
    }
}
