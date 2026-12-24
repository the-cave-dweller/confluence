// The steps tests/qt_shots.py runs inside the Qt interface. `tour` comes from
// qt/src/Tour.cpp. Each step is [what to do, how long to wait after it]; a
// step that returns false is tried again until it does not.
import QtQuick
import Confluence
import ConfluenceUi

Item {
    id: root
    readonly property bool narrow: tour.option("NARROW") === "1"
    property var steps: []
    property int at: 0
    property int tries: 0

    function tap(name, nth) { return [() => { tour.tap(name, nth ?? 0); }, 450]; }
    function shot(name) { return [() => { tour.shot(name); }, 30]; }
    function type(text) { return [() => { tour.type(text); }, 150]; }
    function key(k) { return [() => { tour.key(k); }, 350]; }
    function wait(ms) { return [() => {}, ms]; }
    function until(check) { return [() => check() ? undefined : false, 350]; }
    function hold(name, nth) { return [[() => { tour.press(name, nth ?? 0); }, 1000], [() => { tour.release(); }, 250]]; }
    function act(name) { return [() => { App.act(name); }, 500]; }
    function closeDialog() { return tap(narrow ? "dialog-back" : "dialog-close"); }
    function check(what, ok) {
        return [() => {
            if (ok())
                return;
            console.warn("[tour] failed:", what);
            tour.shot("failed");
            tour.finish(1);
        }, 10];
    }
    // Scrolls the page to it.
    function reveal(name) {
        return [() => {
            let page = tour.find(name);
            const item = page;
            while (page && page.contentY === undefined)
                page = page.parent;
            if (!page)
                return false;
            const y = item.mapToItem(page.contentItem, 0, 0).y;
            page.contentY = Math.max(0, Math.min(y - page.height / 2, page.contentHeight - page.height));
        }, 300];
    }
    function count(name) { let n = 0; while (tour.find(name, n)) ++n; return n; }
    function scheme(name) { return [() => { Theme.set("scheme", name); }, 250]; }
    function leaveChat() { return narrow ? [tap("chat-back")] : []; }

    // The real daemon with its demo account. Nothing here starts a sign-in on
    // a network: only the pages are opened.
    function demo() {
        return [
            wait(900), shot("01-empty"),
            tap("main-menu"), shot("02-menu"),
            tap("menu-entry", 0), shot("03-networks"),
            tap("net-telegram"), wait(300), shot("04-telegram"), tap("dialog-back"),
            tap("net-whatsapp"), shot("05-whatsapp"), tap("dialog-back"),
            tap("net-matrix"), shot("06-matrix"), tap("dialog-back"),
            tap("net-demo"),
            until(() => count("chat-row") === 3 && !tour.find("net-demo")), shot("07-list"),
            tap("chat-row", 0), until(() => count("bubble") > 1), shot("08-family"), ...leaveChat(),
            tap("chat-row", 1), until(() => count("bubble") > 1), shot("09-ana"),
            tap("entry"), type("Hola, probando"), shot("10-typed"), key(Qt.Key_Return),
            until(() => Chat.detail !== ""), shot("11-writing"), wait(2600), shot("12-reply"),
            tap("stickers"), until(() => tour.find("sticker-cell")), wait(400), shot("13-stickers"),
            ...hold("sticker-cell"), shot("14-hold"), key(Qt.Key_Escape),
            [() => { root.sentBefore = count("bubble"); }, 10],
            tap("sticker-cell"), wait(500), shot("15-sticker-sent"), tap("stickers"),
            tap("send"), wait(1300), check("recording", () => Recorder.active), shot("16-recording"),
            tap("record-send"), wait(1200), shot("17-voice-sent"),
            act("stickers"), wait(300), tap("manager-cell", 1), tap("manager-cell", 2), shot("18-manager"), closeDialog(),
            tap("call-voice"), wait(400), shot("19-call-dialing"), wait(2500), shot("20-call-active"),
            tap("call-hangup"), wait(500), check("call over", () => !Calls.active),
            act("accounts"), shot("21-accounts"), closeDialog(),
            act("appearance"), shot("22-appearance"), closeDialog(),
            act("about"), shot("23-about"), closeDialog(),
        ];
    }
    property int sentBefore: 0

    // The stand-in daemon: several networks, all kinds of messages, sign-ins
    // and calls with video.
    function full() {
        return [
            until(() => count("chat-row") >= 6), shot("30-list"),
            tap("search"), tap("search-field"), type("mar"), shot("31-search"), tap("search"),
            tap("chat-row", 0), until(() => count("bubble") > 3), wait(400), shot("32-end"),
            check("opens at the newest", () => tour.find("messages").fromEnd < 4),
            [() => { const view = tour.find("messages"); view.stuck = false; view.contentY -= view.height * 0.8; }, 400], shot("33-middle"),
            tap("play"), wait(900), check("a voice message plays", () => Player.playing && Player.position > 200), shot("33b-playing"), tap("play"),
            check("and pauses", () => !Player.playing),
            [() => { const view = tour.find("messages"); view.contentY -= view.height * 0.8; }, 400], shot("34-older"),
            [() => { const view = tour.find("messages"); view.positionViewAtEnd(); }, 700],
            [() => { const view = tour.find("messages"); view.positionViewAtEnd(); }, 700],
            // Eight share the time at which the first page ends.
            check("every message is there", () => tour.find("messages").count === 104), shot("35-oldest"),
            [() => { tour.find("messages").toEnd(); }, 400],
            ...hold("bubble", -1), shot("36-message-menu"),
            check("the menu has reply and copy", () => count("menu-entry") === 2),
            tap("reaction-pick", 1), wait(300), shot("37-reacted"),
            ...hold("bubble", -4), wait(100), shot("38-sticker-menu"),
            key(Qt.Key_Escape),
            ...hold("bubble", -1), tap("menu-entry", 0), type("Claro que sí\u2026 a las nueve"), shot("39-replying"), key(Qt.Key_Return), wait(600), shot("40-replied"),
            tap("stickers"), until(() => tour.find("sticker-cell")), wait(300), shot("41-panel-all"),
            tap("sticker-source", 2), shot("42-panel-network"), tap("sticker-source", 0), tap("sticker-tab", 2), shot("43-panel-everything"),
            tap("sticker-tab", 3), shot("44-panel-mood"),
            tap("sticker-search"), tap("sticker-field"), type("amor"), shot("45-panel-search"), tap("sticker-search"),
            ...hold("sticker-cell"), shot("46-hold"), key(Qt.Key_Escape), tap("sticker-add"), shot("47-import"), key(Qt.Key_Escape), tap("stickers"),
            act("stickers"), shot("48-manager"), tap("pack-filter"), shot("49-packs"), key(Qt.Key_Escape),
            tap("pick-all"), shot("50-picked"), tap("add-to"), shot("51-add-to"), key(Qt.Key_Escape),
            // A network without a connection takes none, and says so.
            [() => { Chat.sendText("offline"); }, 500], tap("add-to"), tap("menu-entry", 2), shot("51b-not-connected"),
            check("it says what is not connected", () => root.said[root.said.length - 1] === T.fill("{} is not connected: the stickers were not added", "Matrix")),
            check("the selection stays to try again", () => tour.find("delete-picked") !== null), [() => { Chat.sendText("online"); }, 300],
            tap("delete-picked"), shot("52-delete"), tap("ask-cancel"),
            tap("sync-toggle"), shot("53-sync"), tap("ask-accept"), wait(300), shot("54-synced"),
            tap("sync-undo"), shot("54b-undo"), tap("ask-accept"), wait(200),
            check("the copies are being removed", () => Library.syncText === T.fill("Removing the copies… {} left", 14)), shot("54c-removing"),
            until(() => Library.syncText === T.fill("Missing: {}", "Telegram 6")), check("nothing is left to undo", () => Library.syncCopies === 0), closeDialog(),
            act("add-account"), tap("net-telegram"), wait(200), shot("55-telegram-api"), tap("tg-qr"), wait(700), shot("56-telegram-qr"),
            tap("dialog-back"), tap("dialog-back"), tap("net-whatsapp"), tap("wa-qr"), wait(700), shot("57-whatsapp-qr"),
            tap("dialog-back"), tap("wa-phone"), tap("wa-number"), type("34600000001"), shot("58-phone"), tap("wa-get"), wait(700), shot("59-code"),
            [() => { SignIn.cancel(); SignIn.begin({ kind: "beeper", email: "a@example.org" }); }, 1000], shot("60-input"),
            [() => { SignIn.cancel(); SignIn.begin({ kind: "matrix_sso", homeserver: "example.org" }); }, 1000], shot("61-browser"),
            [() => { SignIn.cancel(); SignIn.begin({ kind: "matrix_password", homeserver: "example.org", user: "a", password: "b" }); }, 1000], shot("62-failed"),
            [() => { SignIn.cancel(); }, 100], tap("dialog-back"), tap("dialog-back"), tap("dialog-back"), closeDialogIfAny(),
            tap("attach"), wait(600), check("the file dialog opens", () => Ui.host.files.item !== null), [() => { Ui.host.files.item.close(); }, 400],
            act("accounts"), shot("63-accounts"), tap("remove-account", 0), shot("64-remove"), tap("ask-cancel"), closeDialog(),
            tap("entry"), type("video"), key(Qt.Key_Return), until(() => Calls.ringing), wait(300), shot("65-ringing"),
            tap("call-accept"), wait(2500), shot("66-video"), tap("call-mute"), shot("67-muted"),
            wait(2500), shot("67b-turned"), tap("call-hangup"), wait(500),
            check("call over", () => !Calls.active),
        ];
    }

    // Chats left in the middle of something.
    function leave() {
        const entry = () => tour.find("entry");
        const go = (account, chat) => [() => { App.openChat(account, chat); }, 700];
        const marta = go("whatsapp-1", "marta"), pablo = go("telegram-1", "pablo");
        const last = () => tour.find("bubble", -1).message;
        return [
            until(() => count("chat-row") >= 6),
            go("whatsapp-1", "team"), check("no calls to a group", () => count("call-voice") + count("call-video") === 0),
            marta, check("but to a person", () => count("call-voice") === 1 && count("call-video") === 1),

            // What is being written stays with its chat.
            tap("entry"), type("Te cuento luego"),
            pablo, check("the text did not come along", () => entry().text === ""), type("Otra cosa"),
            marta, check("it is where it was written", () => entry().text === "Te cuento luego"), shot("90-text-kept"),
            [() => { entry().clear(); }, 100],

            // So does a recording, which ends when its chat is left.
            tap("send"), wait(900), check("it records", () => Recorder.active && !Recorder.held),
            pablo, check("not in another chat", () => !Recorder.active && !Recorder.held && entry().text === "Otra cosa"), shot("91-other-chat"),
            [() => { entry().clear(); }, 100],
            marta, check("it waits in its own", () => Recorder.held && !Recorder.active), shot("92-recording-kept"),
            tap("record-send"), until(() => last().kind === "voice"), wait(400), check("and is sent from there", () => !Recorder.held), shot("93-recording-sent"),

            // A call that rings ends it, too.
            [() => { Chat.sendText("call"); }, 50], tap("send"), until(() => Calls.ringing), wait(300),
            check("nothing records in a call", () => Recorder.held && !Recorder.active), shot("94-ringing"),
            tap("call-hangup"), until(() => !Calls.active), wait(300), shot("95-after-the-call"),
            // What was said about the call is over the last message for a while.
            tap("record-discard"), check("thrown away", () => !Recorder.held), wait(3000),

            // Files that are not there any more are offered again; a picture
            // comes by itself.
            pablo, until(() => last().message === "paper"), check("the document can be downloaded again", () => last().fetchText !== ""), shot("96-files-gone"),
            until(() => !tour.find("file-button", 1)), tap("file-button"), until(() => last().fetchText === ""), wait(300), shot("97-files-back"),

            // Its sticker is deleted elsewhere while it is seen large.
            tap("stickers"), until(() => tour.find("sticker-cell")), wait(300), ...hold("sticker-cell"),
            [() => { Library.applyToAll(["moving"], "remove_sticker"); }, 700], check("it is still there to look at", () => tour.find("preview-send") !== null),
            shot("98-seen-while-deleted"), key(Qt.Key_Escape), wait(200), check("and closes", () => tour.find("preview-send") === null), shot("99-deleted"),
        ];
    }

    // What the interface says, for the steps below.
    property var said: []
    Connections {
        target: App
        function onToast(text) { root.said.push(text); }
    }
    function saidLast(english) { return root.said[root.said.length - 1] === T.of(english); }
    function row(name) {
        for (let n = 0, item; (item = tour.find("chat-row", n)); ++n)
            if (item.name === name)
                return item;
        return null;
    }
    property int openings: 0
    Connections {
        target: Chat
        function onOpened() { ++root.openings; }
        function onClosed() { ++root.openings; }
    }

    // The stand-in daemon fails, goes away and comes back.
    function trouble() {
        const entry = () => tour.find("entry");
        const written = "¿Nos vemos a las nueve?";
        const asleep = "the phone did not answer; it has to be online to send older messages";
        const fling = speed => [() => { tour.find("messages").flick(0, speed); }, 900];
        return [
            until(() => count("chat-row") >= 6),
            check("a chat that changed while its list was on the way", () => row("Marta Gil").unread === 3), shot("80-list"),
            tap("chat-row", 0), until(() => count("bubble") > 3), wait(300),

            // Older messages that do not come are asked for again.
            [() => { Chat.loadOlder(true); }, 300],
            [() => { const view = tour.find("messages"); view.stuck = false; view.positionViewAtEnd(); }, 300],
            check("it says why", () => saidLast(asleep)),
            check("and there may be more", () => Chat.more && tour.find("messages").count === 40), shot("81-history-failed"),
            until(() => !Chat.loading), [() => { Chat.loadOlder(true); }, 500], until(() => !Chat.loading), [() => { Chat.loadOlder(true); }, 500], until(() => !Chat.loading),
            check("every message is there", () => tour.find("messages").count === 104), shot("82-history"),
            [() => { tour.find("messages").toEnd(); }, 400],

            // A chat with little stored, scrolled as a finger does: its last
            // page is short, and the phone sleeps when it is asked for more.
            ...leaveChat(), tap("chat-row", 1), until(() => tour.find("messages").count === 40), wait(400), [() => { root.said = []; }, 10],
            fling(6000), until(() => tour.find("messages").count === 44), wait(300),
            check("it says once why there is no more", () => root.said.length === 1 && saidLast(asleep)), shot("82b-short-history"),
            until(() => !Chat.loading), check("but there may be", () => Chat.more),
            fling(-900), fling(6000), until(() => !Chat.more),
            check("and scrolling asked again", () => root.said.length === 1), ...leaveChat(), tap("chat-row", 0), until(() => tour.find("messages").count === 40), wait(400),

            // A text that is not taken is back in the entry, with its reply.
            ...hold("bubble", -1), tap("menu-entry", 0), type(written), key(Qt.Key_Return),
            until(() => entry().text === written), check("with its reply", () => Chat.reply.id === "m13"),
            check("it says why", () => saidLast("WhatsApp is not connected")), wait(200), shot("83-text-back"),
            key(Qt.Key_Return), wait(500), check("the second time it is taken", () => entry().text === "" && Chat.reply.id === undefined), shot("84-text-sent"),
            // The next note waits until this one has gone.
            wait(3000), type("odd"), key(Qt.Key_Return), until(() => entry().text === "odd"), wait(300), shot("85-not-understood"),
            [() => { entry().clear(); }, 100],

            // The daemon goes away in a call, while something is being written.
            type("cut"), key(Qt.Key_Return), type(written), [() => { root.openings = 0; }, 10],
            until(() => Calls.ringing), tap("call-accept"), wait(900), check("the call is on", () => Calls.active && !Calls.ringing), shot("86-call"),
            until(() => !Calls.active), wait(300), shot("87-gone"),
            check("the daemon is out of reach", () => Accounts.notice === T.of("Background service not reachable")),
            until(() => tour.find("bubble", -1).message.message === "missed"), wait(300), shot("88-back"),
            check("what was being written is still there", () => entry().text === written && root.openings === 0),
            check("the call is over", () => !Calls.active),

            // It comes back as another version.
            [() => { entry().clear(); }, 50], type("newer"), key(Qt.Key_Return), wait(600), ...leaveChat(),
            until(() => Accounts.notice === T.of("The background service is from another version of Confluence. Restart it or the device.")), wait(300), shot("89-other-version"),
        ];
    }
    function closeDialogIfAny() {
        return [() => {
            const name = narrow ? "dialog-back" : "dialog-close";
            if (tour.find(name))
                tour.tap(name);
        }, 400];
    }

    // The settings of the appearance, in light and with colours.
    function looks() {
        return [
            until(() => count("chat-row") >= 6), tap("chat-row", 0), until(() => count("bubble") > 3), wait(300),
            act("appearance"), tap("scheme", 1), shot("70-light"),
            tap("preset", 5), shot("71-rose"), closeDialog(), shot("72-rose-chat"),
            act("appearance"), tap("preset", 1), closeDialog(), shot("73-ocean-chat"),
            act("appearance"), tap("scheme", 2), tap("preset", 3), closeDialog(), shot("74-sunset-chat"),
            [() => { Theme.applyPreset("System"); Theme.set("wallpaper", tour.option("PHOTO")); Theme.set("text_percent", 130); Theme.set("radius", 4); }, 500], shot("75-wallpaper-large-text"),
            check("the accent of Plasma", () => String(Theme.accent) === "#c83c8c"),
            act("appearance"), tap("color-accent"), shot("76-colour"), tap("color-cancel"), closeDialog(),

            // The animations, with the switch and as the system has them.
            [() => { Theme.applyPreset("System"); Theme.set("wallpaper", undefined); Theme.set("text_percent", 100); Theme.set("radius", undefined); }, 300],
            check("they move at first", () => Motion.on && Motion.normal === 180 && Motion.media === "always" && count("moving-picture") === 1),
            act("appearance"), reveal("media-motion"), shot("77-motion"), tap("motion", 2),
            check("off", () => !Motion.on && Motion.quick + Motion.normal + Motion.slow === 0 && Motion.media === "tap"), shot("77b-motion-off"), closeDialog(),
            check("the sticker waits", () => count("moving-picture") === 0 && count("play-mark") === 1), shot("78-sticker-waits"),
            tap("play-mark"), check("a tap plays it", () => count("moving-picture") === 1 && count("play-mark") === 0), shot("78b-sticker-plays"),
            until(() => count("play-mark") === 1), check("three times", () => count("moving-picture") === 0),
            act("appearance"), reveal("media-motion"), tap("media-motion", 2), closeDialog(),
            check("never", () => Motion.media === "never" && count("moving-picture") + count("play-mark") === 0), shot("79-sticker-still"),
            [() => { Theme.set("media_motion", undefined); Theme.set("motion", "system"); }, 300], check("on again", () => Motion.on),
            [() => { tour.write(tour.option("PLASMA"), "[Colors:Selection]\nBackgroundNormal=200,60,140\n[KDE]\nAnimationDurationFactor=0\n"); }, 300],
            until(() => !Motion.on), act("appearance"), reveal("media-motion"), check("it says that the system has them off", () => tour.find("choice-subtitle") !== null), shot("79b-system-off"),
            tap("motion", 1), check("the user wins", () => Motion.on && Motion.quick === 120 && tour.find("choice-subtitle") === null), closeDialog(),
            // The other interface saves the file while this one is open.
            [() => { tour.write(tour.option("LOOK"), JSON.stringify({ scheme: "light", accent: "#123456", text_percent: 130, radius: 4, other: "kept" })); }, 500],
            check("a change from outside", () => !Theme.dark && String(Theme.accent) === "#123456"),
            scheme("dark"),
        ];
    }

    function run(list) { steps = steps.concat(list); }
    Component.onCompleted: {
        tour.resize(parseInt(tour.option("WIDTH")), parseInt(tour.option("HEIGHT")));
        const scene = tour.option("SCENE");
        const motion = tour.option("MOTION");
        run([check("the motion asked for", () => !motion || Motion.choice === motion && Motion.on === (motion === "on")), scheme(tour.option("SCHEME") || "dark")]);
        run(scene === "demo" ? demo() : scene === "leave" ? leave() : scene === "looks" ? looks() : scene === "trouble" ? trouble() : full());
        run([[() => { tour.finish(0); }, 100]]);
        next.start();
    }
    Timer {
        id: next
        interval: 300
        onTriggered: {
            if (root.at >= root.steps.length)
                return;
            const step = root.steps[root.at];
            if (step[0]() === false) {
                if (++root.tries > 60) {
                    console.warn("[tour] step", root.at, "never came true:", step[0]);
                    tour.shot("failed");
                    tour.finish(1);
                    return;
                }
                interval = 200;
            } else {
                root.tries = 0;
                ++root.at;
                interval = step[1];
            }
            start();
        }
    }
}
