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
            until(() => count("chat-row") === 4 && !tour.find("net-demo")), shot("07-list"),
            tap("chat-row", 0), until(() => count("bubble") > 1), shot("08-family"), ...leaveChat(),

            // The daemon fetches by its own rules; the rest waits for a tap.
            tap("chat-row", 3), until(() => count("bubble") > 1), shot("08a-media"),
            until(() => viewOf("m-photo") === "here" && viewOf("m-video") === "here" && viewOf("m-song") === "here" && viewOf("m-voice-2") === "here" && viewOf("m-gone") === "gone"),
            check("a document waits", () => viewOf("m-doc") === "remote" && viewOf("m-flaky") === "remote" && viewOf("m-big") === "remote"), shot("08b-media-here"),
            ...tapMessage("file-button", "m-flaky"), until(() => viewOf("m-flaky") === "failed"), shot("08c-failed"), check("it says why", () => saidLast("Connection lost")),
            ...tapMessage("file-button", "m-flaky"), until(() => viewOf("m-flaky") === "here"),
            ...tapMessage("media-tile", "m-big"), until(() => messageOf("m-big").percent >= 15), shot("08d-big-comes"),
            ...tapMessage("media-tile", "m-big"), until(() => viewOf("m-big") === "remote"), check("it was stopped, without a word", () => saidLast("Connection lost")),
            ...tapMessage("media-tile", "m-photo"), check("the picture is seen", () => viewing("m-photo")), shot("08e-photo"),
            key(Qt.Key_Right), check("then the video, which waits", () => viewing("m-video") && !film().playing), until(() => film().drawn || film().length > 0), shot("08f-video"),
            key(Qt.Key_Escape), check("closed", () => !tour.find("viewer-pages")),
            ...tapMessage("media-tile", "m-video"), until(() => film()?.playing && film().position > 300), shot("08g-video-plays"),
            tap("viewer-close"), check("closed again", () => !tour.find("viewer-pages")),
            ...tapMessage("play", "m-song"), wait(800), check("the sound plays", () => Player.playing && Player.position > 200), shot("08h-song"), ...tapMessage("play", "m-song"),
            check("it waits, and its bar stays", () => !Player.playing && Player.message === "m-song" && tour.find("player-bar")), tap("bar-close"), check("closed", () => Player.track === "" && !tour.find("player-bar")),
            ...leaveChat(),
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
            check("and pauses", () => !Player.playing), tap("bar-close"),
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
            check("above what can be done", () => tour.find("toast").mapToItem(null, 0, 0).y + tour.find("toast").height < tour.find("add-to").mapToItem(null, 0, 0).y),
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

    // Where a message is in the conversation on screen, and what is shown of
    // it, also when it is out of view.
    Instantiator {
        id: every
        model: Chat
        delegate: QtObject {
            required property string message
            required property string kind
            required property string fileState
            required property int percent
        }
    }
    function rowOf(message) {
        for (let row = 0; row < every.count; ++row)
            if (every.objectAt(row).message === message)
                return row;
        return -1;
    }
    // Twice: rows that come into being on the way have their height a frame
    // later, and move what is above them.
    function goTo(message) {
        const go = () => {
            const view = tour.find("messages");
            view.stuck = false;
            view.positionViewAtIndex(rowOf(message), ListView.Center);
        };
        return [[go, 150], [go, 150]];
    }
    // The nth item of a name that belongs to a message, once it is in view.
    function nthOf(name, message) {
        for (let n = 0, item; (item = tour.find(name, n)); ++n) {
            let owner = item;
            while (owner && owner.message?.message === undefined)
                owner = owner.parent;
            if (owner?.message.message === message)
                return n;
        }
        return -1;
    }
    function messageOf(id) { return every.objectAt(rowOf(id)); }
    function viewOf(id) { return messageOf(id)?.fileState; }
    function tapMessage(name, message) { return [...goTo(message), [() => { tour.tap(name, nthOf(name, message)); }, 350]]; }

    // The viewer.
    function film() { return tour.find("film"); }
    function page() { return tour.find("viewer-pages")?.currentItem; }
    function viewing(message) { return page()?.message === message && page().current; }
    // What it says under the page, and of one that does not play.
    function words() { return tour.find("viewer-words")?.text ?? ""; }
    function complains(english) { return tour.find("viewer-trouble").text === T.of(english); }
    // How often the conversation was loaded again, and what played then.
    property int reloads: 0
    property var films: null
    // How often the stand-in daemon was asked for something.
    function asked(method) { return tour.read(tour.option("LOG")).split('"method": "' + method + '"').length - 1; }
    // Every page of the conversation, from its end.
    function pages(name, many) {
        const out = [[() => { const view = tour.find("messages"); view.stuck = false; view.positionViewAtBeginning(); }, 300]];
        for (let i = 0; i < many; ++i)
            out.push(shot(name + String.fromCharCode(97 + i)), noOverflow(name + " " + i), [() => {
                const view = tour.find("messages");
                view.contentY = Math.max(view.originY, view.contentY - view.height * 0.85);
            }, 300]);
        return out;
    }
    // One message that is too wide makes nothing else so here, but it would
    // be cut.
    function noOverflow(where) {
        return check("nothing is wider than its place: " + where, () => {
            const wide = [tour.overflow("messages")];
            for (let n = 0; tour.find("bubble", n); ++n)
                wide.push(tour.overflow("bubble", n));
            const found = wide.filter(text => text !== "");
            if (found.length > 0)
                console.warn("[tour]", found.join("\n"));
            return found.length === 0;
        });
    }

    // Files in every state, seen and stopped and fetched.
    function media() {
        const open = chat => [() => { App.openChat("whatsapp-1", chat); }, 700];
        const states = [].concat(...["image", "video", "voice", "file"].map(kind => ["here", "remote", "running", "failed", "gone"].map(state => kind + "-" + state)));
        const wanted = { here: "here", remote: "remote", running: "downloading", waiting: "waiting", failed: "failed", gone: "gone" };
        const zoomed = () => page().zoom;
        let before = 0;
        return [
            until(() => count("chat-row") >= 8), open("files"), until(() => tour.find("messages").count === 28), wait(300),
            check("each is shown as it is", () => states.every(id => viewOf(id) === wanted[id.split("-")[1]])),
            ...pages("a0-states-", narrow ? 10 : 8),
            check("and nothing was asked for", () => asked("list_transfers") === 1 && asked("fetch_media") + asked("cancel_transfer") === 0),

            // Taps in the conversation.
            ...tapMessage("play", "voice-running"), until(() => viewOf("voice-running") === "remote"), check("a tap stops it", () => asked("cancel_transfer") === 1 && root.said.length === 0),
            ...tapMessage("play", "voice-remote"), until(() => viewOf("voice-remote") === "here"), until(() => Player.playing), check("it plays by itself", () => Player.message === "voice-remote"), shot("a1-voice"), tap("bar-close"),
            ...tapMessage("file-button", "file-remote"), until(() => viewOf("file-remote") === "failed"), check("it says why", () => saidLast("Connection lost")), wait(100), shot("a2-failed"),
            ...tapMessage("file-button", "file-remote"), until(() => viewOf("file-remote") === "here"),
            [() => { root.said = []; before = asked("fetch_media"); }, 10], ...tapMessage("file-button", "file-gone"), until(() => asked("fetch_media") > before), wait(300),
            check("still gone, which the message says already", () => viewOf("file-gone") === "gone" && root.said.length === 0),

            // A picture: as large as the window, larger, and the ones beside it.
            wait(3000), ...tapMessage("media-tile", "image-here"), check("the picture is seen", () => viewing("image-here") && zoomed() === 1), shot("a3-viewer"),
            [() => { tour.tapTwice("viewer-pages"); }, 400], check("two taps make it larger", () => zoomed() > 1.5), shot("a4-zoomed"),
            [() => { tour.drag("viewer-pages", 0, 150); }, 400], check("it is moved", () => page().pan.y > 50 && viewing("image-here")), shot("a5-moved"),
            [() => { tour.tapTwice("viewer-pages"); }, 400], check("and back", () => zoomed() === 1),
            [() => { tour.wheel("viewer-pages", true); tour.wheel("viewer-pages", true); }, 300], check("the wheel", () => Math.abs(zoomed() - 1.5625) < 0.01),
            key(Qt.Key_Plus), check("the keys", () => zoomed() > 1.9), key(Qt.Key_0), check("all of it", () => zoomed() === 1),
            wait(3300), check("the bars go", () => !tour.find("viewer-close")), shot("a6-alone"),
            [() => { tour.drag("viewer-pages", parseInt(tour.option("WIDTH")) * 0.4, 0); }, 700], check("a finger turns the page", () => viewing("image-remote")),
            until(() => page().fileState === "here"), wait(300), shot("a7-came"), check("asked for once", () => asked("fetch_media") >= 1),
            key(Qt.Key_Left), check("one on its way", () => viewing("image-running")), shot("a8-running"),
            key(Qt.Key_Left), key(Qt.Key_Left), until(() => viewing("image-failed") && page().fileState === "here"),
            [() => { before = asked("fetch_media"); }, 10], key(Qt.Key_Left), wait(400), check("one that is gone is not asked for", () => viewing("image-gone") && page().fileState === "gone" && asked("fetch_media") === before), shot("a9-gone"),
            tap("viewer-mark"), until(() => asked("fetch_media") > before), until(() => page().fileState === "gone"), check("still gone", () => root.said.length === 0),
            key(Qt.Key_Escape), check("closed", () => !tour.find("viewer-pages") && tour.find("entry").activeFocus || !tour.find("viewer-pages")),

            // Videos.
            ...tapMessage("play", "voice-here"), wait(300), ...tapMessage("media-tile", "video-here"), until(() => film()?.playing && film().position > 400),
            check("one sound at a time", () => !Player.playing), check("there is a picture", () => film().drawn), shot("b1-video"),
            [() => { Player.stop(); }, 300], key(Qt.Key_Space), check("it waits", () => !film().playing), [() => { before = film().position; }, 10], tap("viewer-sound"), check("quiet", () => film().muted), shot("b2-paused"),
            tap("viewer-seek"), check("somewhere else", () => film().position > before + 500), key(Qt.Key_Left), check("back to the start", () => film().position < 300),
            key(Qt.Key_Left), check("then the one before", () => viewing("video-remote")), until(() => page().fileState === "here"), wait(300), check("which waits to be played", () => !film().playing), shot("b3-came"),
            // Moved before it has shown anything: that is no failure.
            key(Qt.Key_Right), wait(300), check("at its end", () => film().position === film().length && !page().broken), tap("viewer-seek"), wait(300),
            check("in the middle", () => Math.abs(film().position - 2500) < 200 && !film().playing && !page().broken), shot("b3b-moved"),
            key(Qt.Key_Space), until(() => film().drawn && film().position > 2600), check("it plays from there", () => film().playing && !page().broken),
            tap("viewer-close"), check("closed", () => !film()),
            ...tapMessage("media-tile", "video-odd"), until(() => tour.find("viewer-trouble")), check("a decoder is missing", () => complains("This video needs a decoder that is not installed (gstreamer1.0-libav).")), shot("b4-decoder"), tap("viewer-other"), tap("viewer-close"),
            ...tapMessage("media-tile", "video-damaged"), until(() => tour.find("viewer-trouble")), check("it is not for want of a decoder", () => complains("Could not play the video")), shot("b4b-damaged"), tap("viewer-close"),

            // One that is asked for opens when it is here.
            [() => { Chat.sendText("clean"); }, 500], until(() => viewOf("video-remote") !== "here"), ...goTo("image-here"), wait(300), shot("b5-cleaned"),
            ...tapMessage("media-tile", "video-remote"), until(() => film()?.playing), shot("b6-opened"), key(Qt.Key_Escape),
            // Unless the user went on to something else.
            ...tapMessage("media-tile", "video-here"), act("about"), until(() => viewOf("video-here") === "here"), wait(300), check("not over a dialog", () => !tour.find("viewer-pages")), closeDialog(),

            // Seen while its file is deleted.
            ...tapMessage("media-tile", "video-remote"), until(() => film()?.drawn), key(Qt.Key_Space), [() => { Chat.sendText("clean"); }, 600],
            check("it stays", () => film()?.drawn), shot("b7-deleted"), key(Qt.Key_Escape),

            // Its message is deleted for everyone: what is said is still of it,
            // and what is said of the next one is not. It does not come back.
            ...tapMessage("media-tile", "image-remote"), until(() => viewOf("image-remote") === "here"), ...tapMessage("media-tile", "image-here"), until(() => viewOf("image-here") === "here"),
            ...tapMessage("media-tile", "image-here"), check("with its words", () => viewing("image-here") && words() === "Las cuentas del año, línea por línea"),
            [() => { Chat.sendText("revoke image-here"); }, 700], check("deleted, and still on show", () => messageOf("image-here").kind === "deleted" && viewing("image-here") && words() === "Las cuentas del año, línea por línea"), shot("b8-revoked"),
            key(Qt.Key_Left), check("the one before has its own", () => viewing("image-remote") && words() === ""), shot("b9-the-one-before"),
            key(Qt.Key_Left), check("and the next", () => viewing("image-running")), key(Qt.Key_Right), key(Qt.Key_Right), wait(300), check("it is the last one", () => viewing("image-remote")),
            // One that is not here leaves nothing to look at.
            key(Qt.Key_Left), [() => { Chat.sendText("remove image-running"); }, 700], check("the one before, as if turned to", () => viewing("image-waiting") && words() === ""),
            check("the header is that of the page", () => tour.find("viewer-who").text === page().about.who && tour.find("viewer-when").text === page().about.when), key(Qt.Key_Escape),

            // The daemon goes away and comes back while a video plays.
            ...tapMessage("media-tile", "video-here"), until(() => film()?.playing && film().drawn), [() => { root.reloads = 0; root.films = film(); Chat.sendText("restart"); }, 10],
            until(() => root.reloads === 1), wait(300), check("the same goes on", () => viewing("video-here") && film() === root.films && film().position > 1500), shot("ba-back"),
            [() => { film().pause(); before = film().position; Chat.sendText("lose video-here"); }, 300], [() => { Chat.sendText("restart"); }, 10],
            until(() => root.reloads === 2), wait(300), check("also one that is not loaded any more", () => rowOf("video-here") < 0 && viewing("video-here") && film().position === before && film().drawn), shot("bb-not-loaded"),
            key(Qt.Key_Escape), check("closed", () => !tour.find("viewer-pages")),

            open("wide"), until(() => tour.find("messages").count === 14), wait(400), ...pages("c0-wide-", narrow ? 6 : 5),
            [() => { Theme.set("text_percent", 200); }, 400], ...pages("c1-large-", narrow ? 4 : 2), [() => { Theme.set("text_percent", 100); }, 300],
        ];
    }

    // Voice messages: in every state from both sides, the one that plays, and
    // the bar that is there wherever the user goes.
    function voice() {
        const line = id => tour.find("voice-line", nthOf("voice-line", id))?.text;
        let before = 0;
        const marked = id => tour.read(tour.option("LOG")).split('"message": "' + id + '", "method": "mark_played"').length - 1;
        const bar = () => tour.find("player-bar");
        const seek = (id, x, y) => [...goTo(id), [() => { tour.drag("voice-seek", x, y, 200, nthOf("voice-seek", id)); }, 250]];
        const holdAt = (id, x) => [...goTo(id), [() => { tour.hold("voice-seek", x, 0, 200, nthOf("voice-seek", id)); }, 50]];
        const goesOn = what => [[() => { before = Player.position; }, 400], check(what, () => Player.playing && Player.position > before + 200)];
        return [
            until(() => count("chat-row") >= 8), check("no bar", () => !bar()),
            [() => { App.openChat("whatsapp-1", "voices"); }, 700], until(() => tour.find("messages").count === 30), wait(300), ...pages("v0-states-", narrow ? 6 : 5),
            check("nothing was asked for", () => asked("fetch_media") + asked("mark_played") === 0),
            ...goTo("unsent-here-own"), check("why it was not sent", () => tour.find("problem")?.text === T.of("This audio is not Ogg/Opus and no converter is installed (ffmpeg or gstreamer1.0-tools)")), shot("v0-unsent"),

            // One that came in: it plays, and counts as listened to.
            ...goTo("voice-here-theirs"), check("how long it is", () => line("voice-here-theirs") === "0:03"),
            ...tapMessage("play", "voice-here-theirs"), until(() => Player.playing && Player.position > 300),
            check("its times", () => line("voice-here-theirs") === "0:00 / 0:03" || line("voice-here-theirs") === "0:01 / 0:03"), check("the bar", () => bar() && tour.find("bar-title").text === "Notas de voz · " + T.of("Voice message")),
            check("told once, and in use", () => marked("voice-here-theirs") === 1 && asked("fetch_media") === 1), shot("v1-playing"),
            ...tapMessage("play", "voice-here-theirs"), check("it waits", () => !Player.playing), shot("v1b-paused"),
            [() => { tour.tap("speed", nthOf("speed", "voice-here-theirs")); }, 300], check("faster", () => /^1[.,]5×$/.test(Player.speed) && tour.find("bar-speed").text === Player.speed),
            until(() => Settings.value("playback.speed") === 150), shot("v1c-faster"),
            tap("bar-speed"), check("2", () => Player.speed === "2×"), tap("bar-speed"), check("and 1 again", () => Player.speed === "1×"),

            // Along its bars, with a tap and with a finger.
            ...tapMessage("voice-seek", "voice-here-theirs"), check("a tap goes there", () => Math.abs(Player.fraction - 0.5) < 0.05 && !Player.playing), shot("v2-half"),
            ...seek("voice-here-theirs", 40, 0), check("a finger too", () => Player.fraction > 0.6 && !Player.playing), [() => { before = Player.fraction; }, 10],
            // One that goes down scrolls the messages.
            ...seek("voice-here-theirs", 12, 90), check("not one that scrolls", () => Player.fraction === before), ...goTo("voice-here-theirs"),
            [() => { Player.seek(0.1); before = Player.fraction; }, 10], ...tapMessage("play", "voice-here-theirs"), wait(200), check("it goes on from there", () => Player.playing && Player.fraction > before), ...tapMessage("play", "voice-here-theirs"),

            // Under a finger it waits there and does not end, not even at the
            // edge. When the system takes that finger, or the conversation goes
            // from under it, the sound goes on.
            ...tapMessage("play", "voice-here-theirs"), ...holdAt("voice-here-theirs", -50), [() => { before = Player.fraction; }, 400], check("a finger holds it", () => Player.playing && Player.fraction === before && before < 0.4),
            [() => { tour.cancel(); }, 10], ...goesOn("and is taken away"),
            ...holdAt("voice-here-theirs", 200), wait(1200), check("it does not end under it", () => Player.message === "voice-here-theirs" && Player.fraction === 1 && marked("voice-here-own") === 0), shot("v2b-held-at-the-end"),
            [() => { tour.release(); Player.pause(); Player.seek(0.1); Player.resume(); }, 100], check("still that one", () => Player.message === "voice-here-theirs"),
            ...holdAt("voice-here-theirs", -50), [() => { App.openChat("whatsapp-1", "wide"); }, 10], ...goesOn("and the conversation goes"), [() => { App.openChat("whatsapp-1", "voices"); }, 700],
            [() => { Player.pause(); Player.seek(0.5); }, 100], ...goTo("voice-here-theirs"),

            // Wherever the user goes, the bar is there.
            ...leaveChat(), shot("v3-list"), [() => { App.openChat("whatsapp-1", "wide"); }, 700], check("another chat", () => bar() && Player.message === "voice-here-theirs"), shot("v3b-another-chat"),
            tap("bar-title"), until(() => Chat.chat === "voices" && nthOf("play", "voice-here-theirs") >= 0), wait(300), check("a tap shows it", () => nthOf("play", "voice-here-theirs") >= 0), shot("v3c-shown"), wait(1200),
            tap("bar-close"), check("closed", () => !bar() && Player.track === ""), ...goTo("voice-here-theirs"), shot("v3d-closed"),

            // From the middle, without playing it first.
            ...tapMessage("voice-seek", "voice-here-own"), until(() => Player.playing), check("from there", () => Player.fraction >= 0.5 && Player.message === "voice-here-own"), shot("v4-own"), tap("bar-close"),
            check("the user's own is not listened to", () => marked("voice-here-own") === 0),

            // One that has to come first, and one the user stops.
            ...tapMessage("play", "voice-remote-own"), check("on its way", () => viewOf("voice-remote-own") !== "remote" && Player.track === ""), until(() => Player.playing), check("it plays when it is here", () => Player.message === "voice-remote-own"), tap("bar-close"),
            ...tapMessage("play", "voice-running-theirs"), until(() => viewOf("voice-running-theirs") === "remote"), wait(300), check("stopped", () => Player.track === "" && root.said.length === 0),
            ...tapMessage("play", "voice-failed-theirs"), until(() => Player.playing && Player.message === "voice-failed-theirs"), tap("bar-close"),
            ...tapMessage("play", "voice-gone-theirs"), wait(1000), check("still gone, without a word", () => viewOf("voice-gone-theirs") === "gone" && Player.track === "" && root.said.length === 0),

            // One that says nothing of its length, and one without its bars.
            ...tapMessage("play", "short-remote-theirs"), until(() => Player.playing), wait(300), check("the player knows", () => line("short-remote-theirs").endsWith("/ 0:03")), shot("v5-no-length"), tap("bar-close"),
            ...tapMessage("play", "audio-here-theirs"), wait(700), check("a file with its name", () => tour.find("bar-title").text === "Notas de voz · Canción de la abuela con guitarra y palmas.ogg"), shot("v6-audio"),
            ...seek("audio-here-theirs", 30, 0), until(() => Player.track === ""), check("nothing follows it", () => !bar()),

            // No sound in it.
            ...tapMessage("play", "voice-damaged-theirs"), until(() => saidLast("Could not play the audio")), check("it says so", () => line("voice-damaged-theirs") === T.of("Could not play the audio")), wait(300), tap("bar-close"), shot("v7-damaged"), wait(3000),

            // One after another, past what is gone, and from the conversation
            // it left.
            [() => { Player.cycleSpeed(); Player.cycleSpeed(); root.said = []; }, 300], ...tapMessage("play", "q1-here-theirs"), until(() => Player.message === "q3-remote-theirs"), check("it waits for the next", () => Player.waiting || Player.playing), shot("v8-next"),
            [() => { App.openChat("whatsapp-1", "wide"); }, 10], until(() => Player.message === "q4-here-own" && Player.playing), shot("v8b-the-last"), until(() => Player.track === ""), wait(300), check("then the bar goes", () => !bar() && root.said.length === 0),
            check("each was told once", () => marked("q1-here-theirs") === 1 && marked("q3-remote-theirs") === 1 && marked("q2-gone-theirs") + marked("q4-here-own") === 0),
            [() => { Player.cycleSpeed(); App.openChat("whatsapp-1", "voices"); }, 700],

            // A recording and a call have it wait.
            ...tapMessage("play", "heard-here-theirs"), until(() => Player.playing), tap("send"), check("it waits while it records", () => Recorder.active && !Player.playing && Player.track !== ""), shot("v9-recording"),
            tap("record-discard"), check("and stays so", () => !Player.playing), tap("bar-play"), check("until it is asked", () => Player.playing), tap("bar-play"),
            // One that was only touched is no message.
            [() => { root.said = []; Recorder.start(); }, 200], [() => { Recorder.send(); }, 200], check("too short", () => saidLast("Recording too short") && !Recorder.held && asked("send_media") === 0), shot("v9b-too-short"), wait(3000),
            tap("bar-close"),

            // Large text.
            [() => { Theme.set("text_percent", 200); }, 400], ...pages("va-large-", narrow ? 7 : 5), [() => { Theme.set("text_percent", 100); }, 300],
        ];
    }

    // With a daemon that only fetches what it is asked for.
    function older() {
        return [
            until(() => count("chat-row") >= 8), check("it says so", () => Accounts.notice === T.of("The background service is from another version of Confluence. Restart it or the device.")), shot("d0-list"),
            [() => { App.openChat("whatsapp-1", "files"); }, 800], until(() => tour.find("messages").count === 28), ...pages("d1-states-", 3),
            check("nothing was asked for", () => asked("fetch_media") === 0),
            ...tapMessage("media-tile", "image-remote"), check("a tap asks", () => viewOf("image-remote") === "waiting" || viewOf("image-remote") === "here"), shot("d2-coming"),
            until(() => viewOf("image-remote") === "here"), ...tapMessage("sticker-spot", "sticker-waiting"), until(() => viewOf("sticker-waiting") === "here"), wait(200), shot("d3-sticker"),
            ...tapMessage("media-tile", "image-remote"), check("the viewer works", () => viewing("image-remote")), wait(300), shot("d4-viewer"), key(Qt.Key_Escape),
            check("it only got what it knows", () => asked("fetch_media") === 2 && asked("list_transfers") + asked("cancel_transfer") + asked("get_settings") + asked("network_hint") + asked("quit") === 0),
        ];
    }

    // The same one, when it need not stay.
    function replaced() {
        return [
            until(() => Settings.known), wait(500), shot("e0-replaced"),
            // The lists are asked for as soon as it answers; whether there is
            // a call is known before it is told to go.
            check("it was asked to leave, once", () => asked("hello") === 1 && asked("list_calls") >= 1 && asked("quit") === 1),
            check("and for nothing it does not know", () => asked("get_settings") + asked("list_transfers") + asked("network_hint") === 0),
            check("nothing is wrong now", () => Accounts.notice === "" && count("chat-row") === 0),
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
            tap("send"), wait(400), [() => { Chat.sendText("call"); }, 50], until(() => Calls.ringing), wait(300),
            check("nothing records in a call", () => Recorder.held && !Recorder.active), shot("94-ringing"),
            tap("call-hangup"), until(() => !Calls.active), wait(300), shot("95-after-the-call"),
            // What was said about the call is over the last message for a while.
            tap("record-discard"), check("thrown away", () => !Recorder.held), wait(3000),

            // Files that are not there any more are offered again; the daemon
            // brings a picture by itself.
            pablo, until(() => last().message === "paper"), check("the document can be downloaded again", () => last().fileState === "remote"), until(() => viewOf("photo") === "here"), shot("96-files-gone"),
            check("nothing was asked for", () => asked("fetch_media") === 0), tap("file-button"), until(() => last().fileState === "here"), wait(300), shot("97-files-back"),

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
        function onReloaded() { ++root.reloads; }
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
        run(scene === "demo" ? demo() : scene === "leave" ? leave() : scene === "looks" ? looks() : scene === "media" ? media() : scene === "voice" ? voice() : scene === "older" ? older() : scene === "replaced" ? replaced() : scene === "trouble" ? trouble() : full());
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
