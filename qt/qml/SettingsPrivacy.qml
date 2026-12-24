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
}
