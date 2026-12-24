// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
import QtQuick
import Confluence

Scroller {
    id: page
    Component.onCompleted: Library.readSync()

    // What is downloaded by itself over one kind of connection.
    component Rule: ExpandRow {
        id: rule
        property string net
        name: "auto_download." + net
        subtitle: Preferences.rows[name]?.summary ?? ""
        SwitchRow { setting: rule.name + ".images"; title: T.of("Pictures") }
        SwitchRow { setting: rule.name + ".voice"; title: T.of("Voice messages") }
        SwitchRow { setting: rule.name + ".audio"; title: T.of("Audio files") }
        SwitchRow { setting: rule.name + ".video"; title: T.of("Videos") }
        SwitchRow { setting: rule.name + ".files"; title: T.of("Files") }
        PickRow { setting: rule.name + ".max_mb"; title: T.of("Largest file") }
        SwitchRow { setting: rule.name + ".direct"; title: T.of("Private chats") }
        SwitchRow { setting: rule.name + ".groups"; title: T.of("Groups") }
        SwitchRow { setting: rule.name + ".channels"; title: T.of("Channels") }
    }
    Group {
        title: T.of("Automatic download")
        about: Settings.status.metered ? T.of("Connection now: mobile data (metered)") : T.of("Connection now: Wi-Fi or cable")
        foot: T.of("Stickers always download.")
        Rule { net: "unmetered"; title: T.of("On Wi-Fi or cable") }
        Rule { net: "metered"; title: T.of("On mobile data") }
    }
    Group {
        title: T.of("Voice messages")
        SwitchRow { setting: "playback.continue_next"; title: T.of("Play the next one automatically") }
        ActionRow {
            objectName: "converter"
            readonly property string program: Settings.status.voice_converter ?? ""
            name: program ? "" : "warning"
            ink: program ? Theme.text : Theme.readable(Theme.warning, Theme.card)
            title: T.of("Converter for voice messages")
            subtitle: program === "gstreamer" ? "GStreamer" : program || T.of("Not installed. Audio files that are not Ogg/Opus cannot be sent as voice messages. Install ffmpeg or gstreamer1.0-tools.")
        }
    }
    Group {
        title: T.of("Stickers")
        SwitchRow { setting: "stickers.import"; title: T.of("Bring in my stickers from each network"); about: T.of("Favourites, recent ones and packs of your accounts") }
        SyncRow {}
        SyncUndoRow {}
    }
}
