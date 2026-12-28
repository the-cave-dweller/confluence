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
    // With the animations off all is there at once: each picture is taken twice, a
    // moment after the last thing that was done and at its usual time. What the
    // two have in common is up to qt_shots.py.
    readonly property bool twice: tour.option("MOTION") === "off"
    // What goes on by itself in each picture and is never twice the same, by its
    // place: what turns while it waits, plays, is recorded or counts, and a note
    // on its way out.
    property var moves: JSON.parse(tour.read(tour.option("MOVES")) || "{}")
    readonly property var lively: [
        [/^(Spinner|RecordRow|Writing|FilmItem|VideoItem|Toaster)/, () => true],
        [/^MediaMark/, item => item.turns],
        [/^(VoiceNote|PlayerBar)/, item => item.shown ?? item.loaded],
        [/^MessageRow/, item => item.sought],
        // What the daemon tells once it knows: who is there, how far a message got
        // and where a chat begins.
        [/^(Delivery|chat-detail$)/, () => true],
        // What says how long it takes until something happens.
        [/^(waits|code-left)$/, () => true],
        // What is there for a pointer that stays, or that something moved under.
        [/^(hover-bar|tip)$/, () => true],
        [/^(call-ring|call-status|call-back|viewer-time|viewer-seek|viewer-play|messages-bar|moving-picture|play-mark)$/, () => true],
    ]
    // What two pictures of the same run have in common, and those of two do not:
    // what the user recorded, the minute in which a message was sent and how much
    // all of it takes on the disk.
    readonly property var made: [
        [/^(stamp-text|chat-time)$/, () => true],
        [/^/, item => /^[\d,.]+\s[kMGT]?B$/.test(item.text ?? "")],
        [/^VoiceNote/, item => item.voice && item.message.outgoing],
    ]
    function note(name) {
        const places = [];
        const box = (item, once) => {
            const place = item.mapToItem(null, Qt.rect(0, 0, item.width, item.height));
            places.push([place.x, place.y, place.right, place.bottom, once === true]);
        };
        const isOne = (list, item) => list.some(([kind, does]) => (kind.test(item) || kind.test(item.objectName)) && does(item));
        const go = item => {
            if (!item.visible || item.opacity === 0)
                return;
            if (isOne(lively, item)) {
                box(item);
                return;
            }
            if (isOne(made, item))
                box(item, true);
            else if (item.objectName === "chat-begins")
                box(item.parent);
            for (let i = 0; i < item.children.length; ++i)
                go(item.children[i]);
        };
        let top = Ui.host.contentItem;
        while (top.parent)
            top = top.parent;
        go(top);
        moves[name] = places;
        tour.write(tour.option("MOVES"), JSON.stringify(moves));
    }
    function still(step) { step.still = true; return step; }
    function shot(name) {
        const step = [() => {
            if (tour.option("MOTION"))
                note(name);
            tour.shot(name);
        }, 30];
        step.picture = name;
        return step;
    }
    // The picture that is the next thing after a step, if nothing is done before it.
    function next(at) {
        while (++at < steps.length && steps[at].still);
        return steps[at]?.picture ?? "";
    }
    function type(text) { return [() => { tour.type(text); }, 150]; }
    function key(k, held) { return [() => { tour.key(k, held ?? 0); }, 350]; }
    // What is written goes: a narrow window has the Enter key begin a line.
    function enter() { return key(Qt.Key_Return, narrow ? Qt.ControlModifier : 0); }
    function wait(ms) { return still([() => {}, ms]); }
    function until(check) { return [() => check() ? undefined : false, 350]; }
    function hold(name, nth) { return [[() => { tour.press(name, nth ?? 0); }, 1000], [() => { tour.release(); }, 250]]; }
    function act(name, parameter) { return [() => { App.act(name, parameter ?? ""); }, 500]; }
    // Out of the page that is over the others: some of them have no more than
    // the way back.
    function outOf() { return tour.find("dialog-close") ? "dialog-close" : tour.find("dialog-back") ? "dialog-back" : ""; }
    function closeDialog() { return [() => { tour.tap(outOf(), -1); }, 450]; }
    // The account that the daemon has for tests.
    function linkDemo() { return [act("add-account"), tap("net-demo"), until(() => count("chat-row") >= 4 && !tour.find("linked"))]; }
    function check(what, ok) {
        return still([() => {
            if (ok())
                return;
            console.warn("[tour] failed:", what);
            tour.shot("failed");
            tour.finish(1);
        }, 10]);
    }
    // Scrolls the page to it.
    function reveal(name, nth) {
        return [() => {
            let page = tour.find(name, nth ?? 0);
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

    // Calls. The pictures that came from the other side so far.
    property int pictures: 0
    Connections {
        target: Calls
        function onRemotePicture() { ++root.pictures; }
    }
    function say(text) { return [() => { Chat.sendText(text); }, 300]; }
    // A camera is on, and pictures go on coming back.
    function filmed(id) {
        let since = 0;
        return [until(() => Calls.camera === id && !Calls.changing && Calls.seesOwn), [() => { since = root.pictures; }, 300], until(() => root.pictures > since + 5), check("the call goes on with " + id, () => Calls.phase === "going" && Calls.camera === id && Calls.seesRemote)];
    }
    // The other button of a mouse does the same as a finger that stays.
    function tapOther(name) { return [() => { tour.tapOther(name); }, 500]; }
    function inside(...names) {
        return check("the buttons are on the window: " + names.join(), () => {
            let end = -1;
            for (const name of names) {
                const item = tour.find(name), x = item?.mapToItem(null, 0, 0).x ?? -1;
                if (x < end || x + item.width > item.Window.width)
                    return false;
                end = x + item.width;
            }
            return true;
        });
    }

    // With three cameras, and what is sent comes back.
    function callsOfTheDemo() {
        const over = (word, english, name) => [say("/call " + word), until(() => Calls.phase === "over"), wait(200), shot(name), check(word, () => Calls.status === T.of(english) && !Calls.again), until(() => Calls.phase === "")];
        return [
            tap("call-video"), ...filmed("test.front"), shot("21-video"), inside("call-mute", "call-camera", "call-flip", "call-hangup"),
            tap("call-flip"), ...filmed("test.back"), until(() => Settings.value("calls.last_camera") === "test.back"), shot("21a-back"),
            // The third one is only in the menu.
            tap("call-flip"), ...filmed("test.front"), ...hold("call-flip"), offers("every camera", ["Front Camera", "Back Camera 1", "Back Camera 2", "Rotate picture"]), shot("21b-cameras"),
            pick("Back Camera 2"), ...filmed("test.back2"), shot("21c-third"),
            // Half a turn takes two, and the menu stays for them.
            tapOther("call-flip"), pick("Rotate picture"), until(() => Settings.value("calls.rotation.test.back2") === 1), check("it stays", () => entries().length === 4), shot("21d-turned"), key(Qt.Key_Escape),
            check("Escape is for the menu", () => entries().length === 0 && Calls.shown), ...filmed("test.back2"), until(() => tour.find("call-remote").upright), check("both are upright", () => tour.find("call-own").upright), shot("21e-turned"),
            // From the front it goes to the one of the back that was used last.
            tap("call-flip"), ...filmed("test.front"), tap("call-flip"), ...filmed("test.back2"), check("a flip is no choice", () => Settings.value("calls.camera") === "last"),
            tap("call-camera"), until(() => !Calls.cameraOn && !Calls.seesOwn), wait(200), shot("21f-off"), tap("call-camera"), ...filmed("test.back2"),
            tap("call-hangup"), until(() => Calls.phase === ""),

            ...over("busy", "Busy", "22-busy"), ...over("declined", "Declined", "22a-declined"), ...over("missed", "No answer", "22b-missed"), ...over("failed", "The call failed", "22c-failed"),
            ...over("elsewhere", "Answered on another device", "22d-elsewhere"), ...over("noaudio", "Could not use the microphone or the speaker", "22e-no-audio"),
            say("/call lost"), until(() => Calls.phase === "over"), wait(3500), check("it stays, to call again", () => Calls.status === T.of("Connection lost") && Calls.again), shot("22f-lost"),
            tap("call-again"), check("at once", () => Calls.status === T.of("Calling…")), until(() => Calls.status.includes(":")), tap("call-hangup"), until(() => Calls.phase === ""),
            say("/call reconnecting"), until(() => Calls.status === T.of("Reconnecting…")), wait(200), shot("22g-reconnecting"), until(() => Calls.status.includes(":")), tap("call-hangup"), until(() => Calls.phase === ""),
            say("/call connecting"), until(() => Calls.status === T.of("Connecting…")), wait(500), check("not yet", () => !Calls.again), shot("22h-connecting"), until(() => Calls.again), wait(200), shot("22i-call-again"),
            tap("call-again"), until(() => Calls.status.includes(":")), tap("call-hangup"), until(() => Calls.phase === ""), wait(3000),
        ];
    }

    // The daemon's log: what came of the camera, and what was asked.
    function daemonLog() { return tour.read(tour.option("LOG")); }
    function keyPictures() { return daemonLog().split("key picture of").length - 1; }
    function callActions() { return daemonLog().split("\n").filter(line => line.includes('"method": "call"')).map(line => JSON.parse(line.slice(line.indexOf("{"))).action.action); }

    // A phone with two cameras.
    function calls() {
        const marta = [() => { App.openChat("whatsapp-1", "marta"); }, 700];
        const bar = () => tour.find("call-bar"), words = () => tour.find("call-back")?.text ?? "";
        const gone = until(() => Calls.phase === "");
        let keys = 0, sent = 0;
        return [
            until(() => count("chat-row") >= 6), marta, wait(300),
            // One that rings can only be answered or declined.
            say("call"), until(() => Calls.phase === "ringing"), wait(300), shot("k0-ringing"), inside("call-decline", "call-accept"),
            check("as far from one another as it gets", () => tour.find("call-accept").mapToItem(tour.find("call-decline"), 0, 0).x > 140), key(Qt.Key_Escape), check("it still rings", () => Calls.phase === "ringing" && Calls.shown),
            tap("call-accept"), until(() => Calls.phase === "going"), wait(1200), shot("k1-voice"), check("nothing to see", () => count("call-camera") + count("call-flip") + count("call-speaker") === 0), inside("call-mute", "call-hangup"),
            tap("call-mute"), until(() => Calls.muted), shot("k1a-muted"),

            // Left without hanging up. One more call waits for this one.
            tap("call-leave"), wait(400), check("the bar is there", () => !Calls.shown && bar() && words().startsWith(T.of("Call with {} · {}").split("{}")[0] + "Marta Gil")), check("large enough", () => bar().height >= 44 && fingers("call-bar-mute") && fingers("call-bar-hangup")), shot("k2-bar"),
            check("nothing is under it", () => tour.find("send").mapToItem(null, 0, 0).y > 0 && tour.find("chat-menu").mapToItem(null, 0, 0).y >= bar().height),
            tap("call-bar-mute"), until(() => !Calls.muted), say("call Nuria"), wait(1200), check("nothing happens for it", () => !Calls.shown && Calls.name === "Marta Gil"), shot("k2a-another"),
            check("it was not declined", () => !callActions().includes("reject")), [() => { App.openChat("whatsapp-1", "voices"); }, 800], [() => { Player.play("q1-here-theirs"); }, 700],
            check("a voice message can be heard, and each bar has its place", () => Player.playing && tour.find("player-bar").mapToItem(null, 0, 0).y === bar().height), shot("k2b-both-bars"), tap("bar-close"), marta,
            tap("call-back"), wait(300), check("back", () => Calls.shown && Calls.name === "Marta Gil"), key(Qt.Key_Escape), check("and away with a key", () => !Calls.shown && Calls.phase === "going"),
            tap("call-bar-hangup"), until(() => Calls.name === "Nuria"), check("now it is her turn", () => Calls.phase === "ringing" && Calls.shown), wait(200), shot("k3-her-turn"), tap("call-decline"), gone,
            check("one was declined", () => callActions().filter(action => action === "reject").length === 1), wait(400), check("the bar has gone", () => !bar()),
            // The first one is lost while another rings: that one can be answered at once.
            say("call"), until(() => Calls.phase === "ringing"), tap("call-accept"), until(() => Calls.phase === "going"), say("call Nuria"), wait(800), say("lost"), until(() => Calls.name === "Nuria"),
            check("she has the screen", () => Calls.phase === "ringing" && Calls.shown), shot("k3a-lost-and-next"), say("end missed"), until(() => Calls.phase === "over"), check("she gave up", () => Calls.status === T.of("Missed call")), gone,

            // With pictures.
            say("video"), until(() => Calls.phase === "ringing"), wait(300), shot("k4-video-rings"), check("no camera before it is answered", () => !Calls.seesOwn && Calls.camera === ""),
            tap("call-accept"), ...filmed("test.front"), wait(600), shot("k5-video"), inside("call-mute", "call-camera", "call-flip", "call-hangup"),
            [() => { keys = keyPictures(); }, 10], tap("call-flip"), until(() => keyPictures() > keys), ...filmed("test.back"), shot("k5a-back"),
            check("only the last one used is kept", () => changed("calls.last_camera", "test.back") && changes().length === 2), until(() => tour.find("call-remote").upright), wait(200), shot("k5b-it-turned"),
            ...hold("call-flip"), offers("both, and the turns", ["Front Camera", "Back Camera 1", "Rotate picture"]), pick("Front Camera"), ...filmed("test.front"),
            // Nobody is filmed in passing.
            tap("call-leave"), until(() => !Calls.seesOwn), wait(300), check("the other side is told", () => callActions().pop() === "camera" && daemonLog().includes("packet of kind 3")), shot("k6-video-left"),
            tap("call-back"), ...filmed("test.front"), shot("k6a-back-again"),
            // A window without its call would leave nothing to end it with.
            tap("call-leave"), [() => { tour.close(); }, 500], check("closed, it shows the call", () => App.visible && Calls.shown), ...filmed("test.front"),
            // It ends with the menu open.
            ...hold("call-flip"), say("end missed"), until(() => Calls.phase === "over"), wait(300), check("the menu goes with it", () => entries().length === 0 && Calls.status === T.of("Missed video call")), shot("k7-missed"), tap("call-close"), gone,

            // One that is placed.
            tap("call-video"), until(() => Calls.status === T.of("Calling…")), wait(300), shot("k8-calling"), say("answer"), ...filmed("test.front"), say("unheard"), until(() => Calls.status === T.of("Reconnecting…")), wait(200), shot("k8a-reconnecting"),
            check("what is there stays", () => Calls.seesRemote && Calls.seesOwn), until(() => Calls.status.includes(":")), tap("call-leave"), say("end connection_lost"), until(() => Calls.phase === "over"), wait(300), check("it comes back to say so", () => Calls.shown && Calls.again), shot("k8b-lost"),
            [() => { sent = callActions().length; }, 10], tap("call-again"), until(() => callActions().length > sent), check("with pictures, as before", () => callActions().pop() === "start" && Calls.video), wait(300), say("connecting"), until(() => Calls.status === T.of("Connecting…")), until(() => Calls.again), wait(200), shot("k8c-stuck"),
            tap("call-again"), until(() => callActions().slice(-2).join() === "hangup,start"), wait(300), say("end busy"), until(() => Calls.phase === "over"), check("busy", () => Calls.status === T.of("Busy")), wait(300), shot("k8d-busy"), gone,
            // Given up before there is news of it, it is hung up all the same.
            tap("call-voice"), until(() => Calls.phase === "going"), say("end connection_lost"), until(() => Calls.again), [() => { Calls.callAgain(); Calls.hangUp(); }, 800],
            check("it does not come back", () => Calls.phase === "" && callActions().slice(-2).join() === "start,hangup"),
            // With the picture of who it is.
            [() => { App.openChat("whatsapp-1", "voices"); }, 800], tap("call-voice"), until(() => Calls.phase === "going"), wait(400), check("it has a face", () => Calls.face !== "" && tour.find("call-face").path === Calls.face), shot("k8e-face"), tap("call-hangup"), gone, marta,
            // On the narrowest window all of them fit.
            ...(narrow ? [[() => { tour.resize(300, 560); }, 300], say("video"), until(() => Calls.phase === "ringing"), wait(300), shot("k9-narrowest-rings"), inside("call-decline", "call-accept"), tap("call-accept"), ...filmed("test.front"), wait(300), shot("k9a-narrowest"),
                inside("call-mute", "call-camera", "call-flip", "call-hangup"), tap("call-hangup"), gone] : []),
        ];
    }

    // One camera.
    function camera() {
        return [
            until(() => count("chat-row") >= 6), [() => { App.openChat("whatsapp-1", "marta"); }, 700], say("video"), until(() => Calls.phase === "ringing"), tap("call-accept"), ...filmed("test.front"),
            check("nothing to change it for", () => count("call-flip") === 0), inside("call-mute", "call-camera", "call-hangup"), shot("o0-one"),
            ...hold("call-camera"), offers("only the turns", ["Rotate picture"]), check("a long press is no tap", () => Calls.cameraOn), shot("o1-turn"), pick("Rotate picture"), ...filmed("test.front"), check("upright", () => tour.find("call-own").upright), shot("o2-turned"),
            pick("Rotate picture"), ...filmed("test.front"), check("half a turn", () => Settings.value("calls.rotation.test.front") === 2 && !tour.find("call-own").upright), key(Qt.Key_Escape),
            tapOther("call-camera"), offers("with a mouse, too", ["Rotate picture"]), key(Qt.Key_Escape), tap("call-camera"), until(() => !Calls.cameraOn && !Calls.seesOwn),
            tapOther("call-camera"), check("nothing to turn", () => entries().length === 0), wait(200), shot("o3-off"), tap("call-hangup"), until(() => Calls.phase === ""),
        ];
    }

    // Real service and demo chat. One selection should reach the view as
    // two confirmed messages with a single caption and a shared bubble.
    function attachments() {
        const paths = ["RED", "BLUE"].map(name => App.fileUrl(tour.option(name)));
        const sent = item => item && ["sent", "delivered", "read"].includes(item.status) && !item.message.startsWith("local-");
        return [
            wait(900), ...linkDemo(), wait(1000),
            [() => { App.openChat("demo-1", "luis"); }, 800], until(() => count("bubble") > 1),
            [() => { Outgoing.offer(Outgoing.here(), paths, false); }, 700],
            check("two pictures", () => Outgoing.count === 2),
            tap("send-words"), type("Red and blue"), shot("pair-preview"), tap("send-files-go"),
            until(() => sent(saying("Red and blue")) && sent(newest())), wait(600),
            check("one album", () => saying("Red and blue").parts.length === 2 && newest().joined),
            check("one caption", () => rows("Red and blue") === 1), shot("pair-sent"),
        ];
    }

    // The real daemon with its demo account. Nothing here starts a sign-in on
    // a network: only the pages are opened.
    function demo() {
        const open = chat => [() => { App.openChat("demo-1", chat); }, 700];
        const lit = () => tour.find("messages").sought;
        let photo = "", before = 0;
        return [
            wait(900), shot("01-empty"),
            tap("main-menu"), shot("02-menu"), key(Qt.Key_Escape),
            ...linkDemo(), wait(600), shot("07-list"),
            // The daemon keeps the tab and the toggles.
            pickTab("whatsapp"), [() => { Chats.unreadOnly = true; }, 300], until(() => Settings.value("interface.tab") === "whatsapp" && Settings.value("interface.unread_only") === true),
            check("both together", () => seen("wa-neighbours")), shot("07a-unread-in-a-tab"),
            key(Qt.Key_1, Qt.ControlModifier), [() => { Chats.showAll(); }, 300], until(() => Settings.value("interface.tab") === "all" && Settings.value("interface.unread_only") === false),

            // What can be done with a chat, and the archived one.
            ...menuOfChat("family"), offers("a group", ["Mark as read", "Pin", "Mute", "Archive", "Clear chat", "Leave", "Delete and leave"]), shot("07b-menu"), pick("Pin"), until(() => chatNamed("family").pinned), ...menuOfChat("family"), pick("Unpin"), until(() => !chatNamed("family").pinned),
            tap("archive-row"), check("the old flat", () => seen("tg-old-flat")), shot("07c-archive"), key(Qt.Key_Escape),
            tap("search"), type("good"), wait(600), until(() => !Everywhere.looking), check("said last, and in the messages", () => listed().includes("wa-marta") && Everywhere.count > 0), shot("07d-search"), key(Qt.Key_Escape),
            // A group that is made is there, and open. It is not needed below.
            tap(narrow ? "round-new" : "new-chat"), until(() => count("person") > 4), wait(200), shot("07e-new"), tap("new-group"), until(() => count("person") > 4), [() => { tour.find("person-field").forceActiveFocus(); }, 50],
            type("bruno"), until(() => count("person") === 1), key(Qt.Key_Return), [() => { tour.find("person-field").text = ""; }, 100], type("elena"), until(() => count("person") === 1), tap("person"), tap("group-name"), type("Excursión"), check("two of them", () => count("person-chip") === 2), shot("07f-group"),
            tap("group-create"), until(() => Chat.name === "Excursión"), wait(600), check("open", () => App.chatShown && count("group-create") === 0), shot("07g-group-made"), tap("entry"), type("¿A qué hora quedamos?"), enter(), until(() => rows("¿A qué hora quedamos?") === 1), wait(300), ...leaveChat(),
            wait(400), shot("07h-in-the-list"), [() => { root.other = Chat.chat; }, 10], ...menuOfChat(() => root.other), check("its menu", () => entries().includes(T.of("Delete and leave"))), pick("Delete and leave"), check("it asks", () => questionSays().includes(T.of("You will leave the group."))), shot("07i-leave"), tap("ask-accept"), until(() => !Chat.open), until(() => !listed().includes(root.other)),

            open("family"), until(() => count("bubble") > 1), shot("08-family"), ...leaveChat(),

            // The daemon fetches by its own rules; the rest waits for a tap.
            open("media"), until(() => count("bubble") > 1), shot("08a-media"),
            until(() => viewOf("m-photo") === "here" && viewOf("m-video") === "here" && viewOf("m-song") === "here" && viewOf("m-voice-2") === "here" && viewOf("m-gone") === "gone"),
            check("a document waits", () => viewOf("m-doc") === "remote" && viewOf("m-flaky") === "remote" && viewOf("m-big") === "remote"), shot("08b-media-here"),
            ...tapMessage("file-button", "m-flaky"), until(() => viewOf("m-flaky") === "failed"), shot("08c-failed"), check("it says why", () => saidUnreached("Could not download")),
            ...tapMessage("file-button", "m-flaky"), until(() => viewOf("m-flaky") === "here"),
            ...tapMessage("media-tile", "m-big"), until(() => messageOf("m-big").percent >= 15), shot("08d-big-comes"),
            ...tapMessage("media-tile", "m-big"), until(() => viewOf("m-big") === "remote"), check("it was stopped, without a word", () => saidUnreached("Could not download")),
            ...tapMessage("media-tile", "m-photo"), check("the picture is seen", () => viewing("m-photo")), shot("08e-photo"),
            key(Qt.Key_Right), check("then the video, which waits", () => viewing("m-video") && !film().playing), until(() => film().drawn || film().length > 0), shot("08f-video"),
            key(Qt.Key_Escape), check("closed", () => !tour.find("viewer-pages")),
            ...tapMessage("media-tile", "m-video"), until(() => film()?.playing && film().position > 300), shot("08g-video-plays"),
            tap("viewer-close"), check("closed again", () => !tour.find("viewer-pages")),
            ...tapMessage("play", "m-song"), wait(800), check("the sound plays", () => Player.playing && Player.position > 200), shot("08h-song"), ...tapMessage("play", "m-song"),
            check("it waits, and its bar stays", () => !Player.playing && Player.message === "m-song" && tour.find("player-bar")), tap("bar-close"), check("closed", () => Player.track === "" && !tour.find("player-bar")),
            // All the files of it, page after page, and the words.
            tap("chat-menu"), shot("08i-chat-menu"), pick("Media"), until(() => count("media-look") > 2), wait(300), shot("08j-shared"), tap("media-tab", 1), until(() => count("shared-row") > 0), shot("08k-shared-files"), tap("chat-back"),
            tap("chat-menu"), pick("Search in this chat"), type("e"), until(() => count("found-row") > 3), wait(200), shot("08l-search"), tap("found-row", 2), until(() => lit() !== ""), check("it goes there", () => nthOf("bubble", lit()) >= 0), shot("08m-found"),
            // A picture of it, sent once more with some words.
            [() => { photo = Chat.menuOf("m-photo").path; before = rows("Otra vez"); }, 10],
            ...leaveChat(),
            open("ana"), until(() => count("bubble") > 1), shot("09-ana"),
            // Quotes of messages that are not loaded: one comes with older
            // ones, the other never does.
            check("they say what they know", () => messageOf("demo-quote-text").quoteLeads === "demo-old" && rowOf("demo-old") < 0), ...goTo("demo-quote-text"), shot("09a-quotes"),
            ...tapMessage("quote", "demo-quote-text"), until(() => lit() === "demo-old"), check("it went to the original", () => nthOf("bubble", "demo-old") >= 0), shot("09b-original"),
            [() => { root.said = []; }, 10], ...tapMessage("quote", "demo-quote-lost"), until(() => root.said.length > 0), check("it is too far back", () => saidLast("That message is too far back to show here")), shot("09c-too-far"),
            [() => { tour.find("messages").toEnd(); }, 3000],
            tap("entry"), type("Hola, probando"), shot("10-typed"), enter(),
            until(() => Chat.detailTone === "lively"), shot("11-writing"), wait(2600), shot("12-reply"), check("what was sent has one row", () => rows("Hola, probando") === 1),
            // Its menu, and its text changed.
            ...menuOf(() => saying("Hola, probando").message), shot("12a-menu"), pick("Edit"), type(" otra vez"), enter(), until(() => rows("Hola, probando otra vez") === 1), check("changed", () => saying("Hola, probando otra vez").edited && rows("Hola, probando") === 0), shot("12b-edited"),
            // One that does not leave, and is not lost.
            tap("entry"), type("/fail"), enter(), until(() => saying("/fail")?.status === "failed"), wait(200), shot("12c-failed"), check("one row", () => rows("/fail") === 1),
            ...tapMessage("retry", () => saying("/fail").message), wait(1500), until(() => saying("/fail")?.status === "failed"), check("still one", () => rows("/fail") === 1), ...menuOf(() => saying("/fail").message), shot("12d-failed-menu"), pick("Delete"), until(() => rows("/fail") === 0),
            // A look at a file first.
            [() => { Outgoing.offer(Outgoing.here(), [App.fileUrl(photo)], false); }, 700], tap("send-words"), type("Otra vez"), shot("12e-preview"), tap("send-files-go"), until(() => saying("Otra vez") !== null), until(() => ["sent", "delivered", "read"].includes(saying("Otra vez").status) && !saying("Otra vez").message.startsWith("local-")), wait(300), check("one row", () => rows("Otra vez") === 1), shot("12f-sent"),
            tap("stickers"), until(() => tour.find("sticker-cell")), wait(400), shot("13-stickers"),
            ...holdSticker(), shot("14-hold"), key(Qt.Key_Escape),
            [() => { root.sentBefore = count("bubble"); }, 10],
            tapSticker(), wait(500), shot("15-sticker-sent"), tap("stickers"),
            tap("send"), wait(1300), check("recording", () => Recorder.active), shot("16-recording"),
            tap("send"), wait(1200), shot("17-voice-sent"),
            act("stickers"), wait(300), tap("manager-select"), tapSticker(1), tapSticker(2), shot("18-manager"), closeAll(),
            tap("call-voice"), wait(400), shot("19-call-dialing"), wait(2500), shot("20-call-active"),
            tap("call-hangup"), wait(500), check("call over", () => !Calls.active),
            ...callsOfTheDemo(),
            // Photos sent together, a better copy of one, and a chat that
            // turns out to be of somebody with a name.
            open("wa-photos"), until(() => rowOf("demo-files-2") >= 0), wait(300), ...pages("23a-photos-", 2),
            check("albums", () => messageOf("demo-view-1").parts.length === 4 && messageOf("demo-view-5").parts.length === 2 && messageOf("demo-files-1").parts.length === 2 && !messageOf("demo-between").joined),
            ...tapMessage("media-tile", "demo-view-3"), until(() => viewing("demo-view-3") && page().fileState === "here"), wait(300), shot("23b-third-part"), key(Qt.Key_Escape),
            ...goTo("demo-plain-1"), check("the usual copy", () => messageOf("demo-plain-1").quality !== "hd"), shot("23c-first-copy"), [() => { before = tour.find("messages").count; }, 10], say("/hd"), ...tapMessage("media-tile", "demo-plain-1"), until(() => viewing("demo-plain-1")),
            until(() => messageOf("demo-plain-1").quality === "hd"), until(() => page().fileState === "here"), wait(500), check("the better one took its place", () => viewing("demo-plain-1") && tour.find("messages").count === before + 1), shot("23d-better-copy"), key(Qt.Key_Escape), ...goTo("demo-plain-1"), shot("23e-with-its-mark"),
            say("/album"), until(() => tour.find("messages").count === before + 5 && newest().joined), wait(500), shot("23f-one-by-one"), ...leaveChat(),
            open("wa-15550126"), until(() => count("bubble") > 0), tap("entry"), type("Hola"), wait(200), shot("23g-a-number"), say("/rename"), until(() => Chat.chat === "wa-otto"), wait(500),
            check("still what was written", () => tour.find("entry").text === "Hola"), shot("23h-a-name"), [() => { tour.find("entry").clear(); }, 100], ...leaveChat(), check("one chat", () => listed().includes("wa-otto") && !listed().includes("wa-15550126")), shot("23i-list"),
            // Someone whose name and messages are wider than any phone.
            open("tg-stargazers"), until(() => count("bubble") > 0), wait(300), ...pages("23j-wide-", 2), ...leaveChat(),

            act("about"), shot("23-about"), closeDialog(),

            // The settings, with what the daemon really takes and downloads.
            act("settings"), until(() => Preferences.about.storage.summary !== ""), shot("24-settings"),
            check("every page", () => Preferences.pages.join() === "general,notifications,media,storage,privacy,appearance,accounts"),
            ...turnTo("general"), shot("24a-general"), check("the camera of calls is as it was", () => Settings.value("calls.camera") === "last"),
            // Off and on again in the same row, with nothing started anew.
            ...turnTo("notifications"), tap("notifications.enabled"), wait(400), check("off", () => Settings.value("notifications.enabled") === false && Preferences.rows["notifications.sound"].greyed), shot("24b-notifications-off"),
            tap("notifications.enabled"), wait(400), check("and on", () => Settings.value("notifications.enabled") === true && !Preferences.rows["notifications.sound"].greyed), shot("24c-notifications"),
            ...turnTo("media"), tap("auto_download.metered"), wait(200), shot("24d-media"),
            ...turnTo("storage"), until(() => count("conversation") > 0), shot("24e-storage"), reveal("clear"), tap("clear"), shot("24f-clear"), tap("ask-cancel"),
            reveal("conversation"), tap("conversation"), wait(200), reveal("conversation-empty"), shot("24g-conversation"), tap("conversation-empty"), shot("24h-empty"), [() => { root.said = []; before = Storage.conversations.length; }, 10],
            tap("ask-accept"), until(() => root.said.length > 0), check("they are gone", () => Storage.conversations.length === before - 1), wait(300), shot("24i-emptied"),
            ...turnTo("privacy"), shot("24j-privacy"),
            ...turnTo("appearance"), shot("24k-appearance"),
            ...turnTo("accounts"), shot("24l-accounts"),
            tap("accounts.connect.demo-1"), until(() => Preferences.accounts["demo-1"].light === "off"), wait(200), shot("24m-paused"), tap("accounts.connect.demo-1"), until(() => Preferences.accounts["demo-1"].light === "well"),
            tap("account"), wait(300), shot("24n-account"), tap("reconnect"), wait(500), until(() => Preferences.accounts["demo-1"].light === "well"), shot("24o-connected"), closeAll(),

            // One that fails, and one that is signed out. The demo account does
            // what it is told in a chat.
            open("ana"), [() => { Chat.sendText("/error The server at example.org does not answer: connection refused (os error 111)"); }, 300], ...leaveChat(),
            act("accounts"), until(() => Preferences.accounts["demo-1"].light === "failed"), shot("24p-failed"), tap("account"), wait(300), shot("24q-why"), check("the whole of it", () => tour.find("account-problem").text.endsWith("(os error 111)") && count("relink") === 1),
            tap("reconnect"), until(() => Preferences.accounts["demo-1"].light === "well"), check("it is over", () => count("relink") === 0), closeAll(),
            open("ana"), [() => { Chat.sendText("/logout"); }, 300], ...leaveChat(),
            act("accounts"), until(() => Preferences.accounts["demo-1"].word === T.of("Needs to be linked again")), shot("24r-signed-out"), tap("account"), wait(300), shot("24s-link-again"), closeAll(),
        ];
    }

    // Goes to a page of the settings, which are open.
    function turnTo(page) {
        return [[() => {
            if (!narrow || tour.find("page-" + page))
                return;
            tour.tap("dialog-back");
            return false;
        }, 300], tap("page-" + page), wait(200), rowsFit(page)];
    }
    function rowsFit(where) {
        return check("every row is as wide as its page: " + where, () => {
            for (let n = 0; tour.find("rows", n); ++n)
                if (tour.overflow("rows", n) !== "") {
                    console.warn("[tour]", tour.overflow("rows", n));
                    return false;
                }
            return true;
        });
    }
    // Out of all of them, however deep.
    function closeAll() {
        return [() => {
            if (outOf() === "")
                return;
            tour.tap(outOf(), -1);
            return false;
        }, 300];
    }
    // The one key of the settings that was sent last, and to what.
    function changes() { return tour.read(tour.option("LOG")).split("\n").filter(line => line.includes('"method": "set_settings"')).map(line => JSON.parse(line.slice(line.indexOf("{"))).changes); }
    function changed(name, value) {
        const all = changes();
        let sent = all[all.length - 1];
        for (const part of Settings.parts(name)) {
            if (Object.keys(sent).join() !== part)
                return false;
            sent = sent[part];
        }
        return sent === value;
    }
    function rowOn(name) { return Preferences.rows[name]; }
    function shownIn(name, nth) {
        const text = tour.find(name, nth ?? 0);
        return text?.text ?? "";
    }

    // Every page of the settings, with accounts of many networks.
    function settings() {
        const wants = (name, value) => check("only " + name, () => Settings.value(name) === value && changed(name, value));
        const talk = word => [[() => { App.openChat("matrix-1", "room"); }, 700], [() => { Chat.sendText(word); }, 500], ...leaveChat()];
        const light = (id, name) => until(() => Preferences.accounts[id]?.light === name);
        const greyed = (reason, ...names) => check("they wait: " + names.join(), () => names.every(name => rowOn(name).greyed && rowOn(name).note === T.of(reason) && tour.find(name)?.subtitle === T.of(reason)));
        let sent = 0;
        return [
            until(() => count("chat-row") >= 6), tap("main-menu"), shot("s0-menu"), offers("what there is, and the keys only where there is room for them", ["Settings", "Sticker manager", ...(narrow ? [] : ["Keyboard shortcuts"]), "About Confluence"]), tap("menu-entry", 0),
            until(() => Preferences.about.storage.summary !== ""), shot("s1-index"),
            check("seven pages", () => Preferences.pages.every(page => tour.find("page-" + page)) && Preferences.pages.length === 7), check("large enough", () => fingers("page-general")),
            check("nothing was changed", () => changes().length === 0),

            ...turnTo("general"), tap("service.background"), wait(300), wants("service.background", false), greyed("Needs \"Stay connected with the window closed\"", "service.autostart"), shot("s2-general"),
            tap("service.autostart"), check("it cannot be touched", () => changes().length === 1),
            ...turnTo("notifications"), check("only while the window is open", () => rowOn("notifications.enabled").note === T.of("Only while the window is open") && !rowOn("notifications.enabled").greyed), shot("s3-notifications"),
            ...turnTo("general"), tap("service.background"), wait(300), wants("service.background", true), check("it can again", () => !rowOn("service.autostart").greyed), tap("service.autostart"), wait(300), wants("service.autostart", false), tap("service.autostart"), wait(300), wants("service.autostart", true),
            check("as it is at first", () => shownSubtitle("calls.camera") === T.of("Last used")), tap("calls.camera"), offers("both cameras", ["Last used", "Front Camera", "Back Camera 1"]), shot("s2a-cameras"), pick("Back Camera 1"), wait(300), wants("calls.camera", "test.back"), shot("s2b-camera"),
            // It was unplugged since.
            [() => { Settings.set("calls.camera", "usb.1"); }, 400], check("it keeps its place", () => shownSubtitle("calls.camera") === T.fill("{} (not connected)", "usb.1")), shot("s2c-gone"), tap("calls.camera"), offers("with the others", ["Last used", "Front Camera", "Back Camera 1", T.fill("{} (not connected)", "usb.1")]), key(Qt.Key_Escape), [() => { Settings.set("calls.camera", "last"); }, 300],

            ...turnTo("notifications"), tap("notifications.enabled"), wait(300), wants("notifications.enabled", false),
            greyed("Message notifications are off", "notifications.preview", "notifications.sound", "notifications.groups", "notifications.accounts.whatsapp-1"), check("not the calls", () => !rowOn("notifications.calls").greyed), shot("s3a-off"),
            [() => { sent = changes().length; }, 10], tap("notifications.preview"), tap("notifications.groups"), check("nothing happens", () => changes().length === sent && count("menu-entry") === 0),
            tap("notifications.enabled"), wait(300), wants("notifications.enabled", true),
            tap("notifications.groups"), shot("s3b-groups"), check("three ways", () => count("menu-entry") === 3), tap("menu-entry", 1), wait(200), wants("notifications.groups", "mentions"), shot("s3c-mentions"),
            tap("notifications.calls"), wait(200), wants("notifications.calls", false),
            reveal("notifications.accounts.whatsapp-2"), tap("notifications.accounts.whatsapp-2"), wait(200), wants("notifications.accounts.whatsapp-2", false), shot("s3d-accounts"),

            ...turnTo("media"), shot("s4-media"), check("what goes over each", () => shownSubtitle("auto_download.unmetered").startsWith(T.of("Pictures") + ", ")),
            tap("auto_download.unmetered"), wait(300), rowsFit("with its rules"), shot("s4a-unmetered"), tap("auto_download.unmetered.images"), wait(300), wants("auto_download.unmetered.images", false), reveal("auto_download.unmetered.max_mb"), tap("auto_download.unmetered.max_mb"), shot("s4b-largest"),
            tap("menu-entry", 2), wait(200), wants("auto_download.unmetered.max_mb", 5), check("and the line says so", () => shownSubtitle("auto_download.unmetered").endsWith("5 MB")), tap("auto_download.unmetered"), wait(300),
            tap("auto_download.metered"), wait(300), shot("s4c-metered"), tap("auto_download.metered"), wait(300), reveal("sync-toggle"), shot("s4d-stickers"),
            tap("stickers.import"), wait(200), wants("stickers.import", false), tap("playback.continue_next"), wait(200), wants("playback.continue_next", false),
            // The same as in the sticker manager.
            tap("sync-toggle"), shot("s4e-sync"), tap("ask-accept"), wait(300), check("on, and nothing to take back while it copies", () => Library.syncOn && count("sync-undo") === 0 && tour.find("sync-bar") !== null), shot("s4ea-copying"),
            closeAll(), act("stickers"), check("there too, for as long as it copies", () => Library.syncOn && (tour.find("sync-bar") !== null) === (Library.syncCopies < 14)), until(() => Library.syncCopies === 14), tap("manager-more"), check("and it can be undone", () => entries().includes(T.of("Remove the copies"))), key(Qt.Key_Escape), closeDialog(),
            act("settings"), ...turnTo("media"), reveal("sync-undo"), shot("s4f-synced"), closeAll(),
            // What was installed since is found when they are opened again.
            ...talk("ffmpeg"), check("nobody was told", () => !Settings.status.voice_converter), act("settings-page", "media"), check("straight to the page", () => tour.find("converter") !== null), until(() => shownSubtitle("converter") === "ffmpeg"), shot("s4g-converter"), reveal("sync-toggle"), tap("sync-undo"), tap("ask-accept"), until(() => Library.syncCopies === 0 && !Library.syncOn),

            ...turnTo("storage"), shot("s5-storage"), check("the bar has its parts", () => tour.find("storage-bar").parts.length > 3 && Storage.widths(100).every(part => part >= 3)),
            reveal("clear"), shot("s5a-usage"), tap("clear"), wait(200), rowsFit("which files"), shot("s5b-clear"), check("all but the unnamed ones", () => tour.find("ask-accept").enabled), tap("clear-files"), tap("clear-age"), tap("menu-entry", 2), wait(200), shot("s5c-chosen"),
            [() => { root.said = []; }, 10], tap("ask-accept"), until(() => root.said.length > 0), check("what was asked for", () => cleared("images,videos,voice", 30)), check("it says how much", () => root.said[0].startsWith(T.of("Freed {}").replace("{}", ""))), wait(200), shot("s5d-cleared"),
            reveal("storage.images_days"), tap("storage.images_days"), shot("s5e-ages"), tap("menu-entry", 3), wait(200), shot("s5f-asks"), tap("ask-cancel"), check("not without a yes", () => Settings.value("storage.images_days") === 0),
            tap("storage.images_days"), tap("menu-entry", 3), wait(200), tap("ask-accept"), wait(300), wants("storage.images_days", 7),
            tap("storage.images_days"), tap("menu-entry", 5), wait(300), check("a longer time needs no question", () => count("ask-accept") === 0), wants("storage.images_days", 90),
            // One the daemon does not keep: what there was is back.
            reveal("storage.max_mb"), tap("storage.max_mb"), tap("menu-entry", 2), wait(200), shot("s5g-ceiling"), [() => { root.said = []; }, 10], tap("ask-accept"), wait(400), check("back to what it was", () => saidLast("Could not save the settings") && Settings.value("storage.max_mb") === 0 && tour.find("storage.max_mb").value === 0), shot("s5h-refused"),
            tap("storage.include_sent"), wait(200), wants("storage.include_sent", true),
            reveal("conversations-all"), shot("s5i-conversations"), check("the first ones", () => count("conversation") === 8), tap("conversations-all"), wait(200), check("all of them", () => count("conversation") === Storage.conversations.length && count("conversations-all") === 0),
            reveal("conversation"), tap("conversation"), wait(300), reveal("conversation-empty"), shot("s5j-conversation"), tap("conversation-keep"), wait(400), check("they stay", () => Storage.about[Storage.conversations[0]].keep), shot("s5k-kept"),
            [() => { root.other = Storage.conversations[1]; }, 10], reveal("conversation", 1), tap("conversation", 1), wait(300), check("two are open", () => unfolded().join() === Storage.conversations.slice(0, 2).join()), reveal("conversation"),
            tap("conversation-empty"), wait(200), shot("s5l-empty"), [() => { root.said = []; sent = Storage.conversations.length; }, 10], tap("ask-accept"), until(() => root.said.length > 0), check("one less", () => Storage.conversations.length === sent - 1), check("the other is still open", () => unfolded().join() === root.other), wait(300), shot("s5m-emptied"),

            ...turnTo("privacy"), shot("s6-privacy"), check("what Telegram asks for", () => shownSubtitle("privacy.typing") === T.of("Telegram's terms ask apps to show it") && !rowOn("privacy.typing").greyed),
            ...["read_receipts", "typing", "played", "online"].reduce((all, name) => all.concat([tap("privacy." + name), wait(200), wants("privacy." + name, false)]), []), shot("s6a-all-off"),
            tap("privacy.typing"), wait(200), wants("privacy.typing", true),

            ...turnTo("appearance"), shot("s7-appearance"), reveal("network-mark"), shot("s7a-chat-list"),

            closeAll(), ...talk("bridges down"), ...talk("signed out"),
            act("accounts"), light("matrix-1", "failed"), rowsFit("with longer words"), shot("s8-accounts"), check("which need something", () => Preferences.about.accounts.summary.includes(T.of("1 needs attention"))), check("large enough", () => fingers("account")),
            tap("accounts.connect.telegram-1"), light("telegram-1", "off"), wait(200), wants("accounts.connect.telegram-1", false), check("paused", () => Preferences.accounts["telegram-1"].word === T.of("Paused")), shot("s8a-paused"),
            tap("account", 1), wait(300), shot("s8b-paused-account"), check("it cannot be connected here", () => Preferences.accounts["telegram-1"].rows.reconnect.greyed), tap("dialog-back"), wait(200),
            tap("accounts.connect.telegram-1"), light("telegram-1", "trying"), wait(100), shot("s8c-connecting"), light("telegram-1", "well"),
            tap("account", 3), wait(300), rowsFit("an account"), shot("s8d-beeper"), check("two networks are off", () => Preferences.accounts["beeper-1"].networks.filter(one => one.light === "failed").length === 2 && count("bridge") === 5),
            reveal("reconnect"), tap("reconnect"), light("beeper-1", "trying"), light("beeper-1", "well"), check("asked once", () => asked("reconnect_account") === 1), tap("dialog-back"), wait(200),
            tap("account", 2), wait(300), shot("s8e-signed-out"), check("there is a way back", () => count("relink") === 1 && count("unlock") === 1), tap("relink"), wait(300), shot("s8f-link-again"), closeDialog(), wait(200),
            reveal("unlock"), tap("unlock"), wait(200), shot("s8g-unlock"), tap("ask-cancel"), closeAll(), ...talk("broken"),
            act("accounts"), tap("account", 2), wait(300), shot("s8h-broken"), check("the whole of what is wrong", () => shownIn("account-problem") === T.of("Connection lost")), tap("dialog-back"), wait(200),
            tap("account", 4), wait(300), reveal("remove-account"), tap("remove-account"), wait(200), shot("s8i-remove"), tap("ask-accept"), wait(300), shot("s8j-leaving"), check("it is leaving", () => Accounts.leaving.length === 1),
            until(() => Preferences.accountIds.length === 4), wait(300), check("its page went with it", () => count("account-state") === 0 && count("account") === 4), shot("s8k-removed"),
            tap("add-account"), wait(300), shot("s8l-add"), closeDialog(), closeAll(), key(Qt.Key_Comma, Qt.ControlModifier), wait(300), check("with the keys", () => tour.find("page-general") !== null), closeAll(),
        ];
    }
    property string other
    // The conversations whose rows are open.
    function unfolded() {
        const open = [];
        for (let n = 0; tour.find("conversation", n); ++n)
            if (tour.find("conversation", n).parent.open)
                open.push(tour.find("conversation", n).parent.key);
        return open;
    }
    function shownSubtitle(name) { return tour.find(name)?.subtitle ?? ""; }
    // What was asked to be cleared the last time.
    function cleared(kinds, days) {
        const lines = tour.read(tour.option("LOG")).split("\n").filter(line => line.includes('"method": "clear_storage"'));
        const last = JSON.parse(lines[lines.length - 1].slice(lines[lines.length - 1].indexOf("{")));
        return last.classes.join() === kinds && last.older_than_days === days;
    }

    // A daemon that has settings but not the switches, and keeps no storage.
    function limited() {
        return [
            until(() => count("chat-row") >= 6), act("settings"), until(() => Settings.known), wait(300), shot("t0-index"),
            check("only the pages with something in them", () => Preferences.pages.join() === "general,media,privacy,appearance,accounts" && ["notifications", "storage"].every(page => count("page-" + page) === 0)),
            ...turnTo("general"), until(() => rowOn("calls.camera")?.greyed), wait(200), shot("t0a-general"), check("only the calls, and there is no camera", () => count("service.background") === 0 && shownSubtitle("calls.camera") === T.of("No camera found")),
            ...turnTo("media"), reveal("sync-toggle"), shot("t1-media"), check("nor the rows", () => count("stickers.import") === 0 && count("playback.continue_next") === 1),
            ...turnTo("privacy"), shot("t2-privacy"), check("two of them", () => count("privacy.read_receipts") + count("privacy.typing") + count("privacy.played") === 3 && count("privacy.online") === 0),
            ...turnTo("accounts"), shot("t3-accounts"), tap("account"), wait(300), shot("t4-account"), check("it can be removed", () => count("remove-account") === 1 && count("reconnect") === 0), closeAll(),
            act("settings-page", "storage"), check("a page that is not there leads to the list", () => count("page-media") === 1), closeAll(),

            // The stickers lie by the name of their pack, and that is all.
            [() => { App.openChat("whatsapp-1", "marta"); }, 700], ...withoutPacks(),

            // What is not said to be allowed in a group is not there, on the
            // page about it either.
            [() => { App.openChat("whatsapp-1", "garden"); }, 700], tap("chat-about"), until(() => count("member") > 3), wait(200), shot("t5-group"),
            check("nothing to change in it", () => ["details-name-change", "details-topic-change", "members-add", "details-danger"].every(name => count(name) === 0)),
            ...tapMember("Marcos"), offers("one can write to them", ["Message"]), shot("t5b-member"), key(Qt.Key_Escape), [() => { const page = tour.find("details-page"); page.contentY = page.contentHeight - page.height; }, 300], shot("t5c-end"),
        ];
    }
    property int sentBefore: 0
    property int at0: 0

    // The stand-in daemon: several networks, all kinds of messages, sign-ins
    // and calls with video.
    function full() {
        return [
            until(() => count("chat-row") >= 6), shot("30-list"),
            tap("search"), tap("search-field"), type("mar"), shot("31-search"), tap("search"),
            tap("chat-row", 0), until(() => count("bubble") > 3), wait(400), shot("32-end"),
            check("opens where the new ones begin", () => newsAt() > 40 && newsAt() < 120),
            tap("to-end"), wait(300), check("and goes to the newest", () => tour.find("messages").fromEnd < 4),
            [() => { const view = tour.find("messages"); view.stuck = false; view.contentY -= Math.round(view.height * 0.8); }, 400], shot("33-middle"),
            tap("play"), wait(900), check("a voice message plays", () => Player.playing && Player.position > 200), shot("33b-playing"), tap("play"),
            check("and pauses", () => !Player.playing), tap("bar-close"),
            [() => { const view = tour.find("messages"); view.contentY -= view.height * 0.8; }, 400], shot("34-older"),
            [() => { const view = tour.find("messages"); view.positionViewAtEnd(); }, 700],
            [() => { const view = tour.find("messages"); view.positionViewAtEnd(); }, 700],
            // Eight share the time at which the first page ends.
            check("every message is there", () => tour.find("messages").count === 104), shot("35-oldest"),
            [() => { tour.find("messages").toEnd(); }, 400],
            ...hold("bubble", -1), shot("36-message-menu"),
            check("the menu has what can be done", () => count("menu-entry") === 5),
            tap("reaction-pick", 1), wait(300), shot("37-reacted"),
            ...hold("bubble", -4), wait(100), shot("38-sticker-menu"),
            key(Qt.Key_Escape),
            ...hold("bubble", -1), tap("menu-entry", 0), type("Claro que sí\u2026 a las nueve"), shot("39-replying"), enter(), wait(600), shot("40-replied"),
            tap("stickers"), until(() => tour.find("sticker-cell")), wait(300), shot("41-panel-all"),
            tap("sticker-source"), pick("WhatsApp"), shot("42-panel-network"), tap("sticker-source"), pick("All networks"), ...tapTab("loose"), shot("43-panel-loose"),
            ...tapTab("only:mood:"), shot("44-panel-mood"),
            tap("sticker-field"), type("amor"), shot("45-panel-search"), key(Qt.Key_Escape),
            ...holdSticker(), shot("46-hold"), key(Qt.Key_Escape), tap("sticker-add"), shot("47-import"), key(Qt.Key_Escape), tap("stickers"),
            act("stickers"), shot("48-manager"), ...holdSticker(), tap("manager-more"), pick("Select all shown"), shot("50-picked"), tap("delete-picked"), shot("52-delete"), tap("ask-cancel"), tap("manager-select"),
            tap("sync-toggle"), shot("53-sync"), tap("ask-accept"), until(() => Library.syncCopies === 14), shot("54-synced"),
            tap("manager-more"), pick("Remove the copies"), shot("54b-undo"), tap("ask-accept"), wait(200),
            check("the copies are being removed", () => Library.syncText === T.fill("Removing the copies… {} left", 14)), shot("54c-removing"),
            until(() => Library.syncText === T.fill2("{} is missing {} stickers", "Telegram", 6)), check("nothing is left to undo", () => Library.syncCopies === 0), closeAll(),
            tap("attach"), tap("menu-entry", 1), wait(600), check("the file dialog opens", () => Ui.host.files.item !== null), [() => { Ui.host.files.item.close(); }, 400],
            act("accounts"), shot("63-accounts"), tap("account", 0), wait(300), reveal("remove-account"), tap("remove-account"), shot("64-remove"), tap("ask-cancel"), closeAll(),
            tap("entry"), type("video"), enter(), until(() => Calls.phase === "ringing"), wait(300), shot("65-ringing"),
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
            required property string body
            required property bool outgoing
            required property bool news
            required property string quoteWhat
            required property string status
            required property bool edited
            required property string waits
            required property string quoteLeads
            required property bool goesUp
            required property bool stoppable
            required property string quality
            required property bool joined
            required property var parts
            required property string place
            required property string day
            required property string face
            required property int senderColor
            required property int quoteColor
            required property var card
            required property var reactions
            required property real length
        }
    }
    function rowOf(message) {
        for (let row = 0; row < every.count; ++row)
            if (every.objectAt(row).message === message)
                return row;
        return -1;
    }
    // One that gets its id on the way is asked for by a function.
    function idOf(message) { return typeof message === "function" ? message() : message; }
    // The row a message is seen in: a part of an album is in that of the first
    // of them.
    function holdingRow(message) {
        let row = rowOf(message);
        while (row >= 0 && every.objectAt(row).joined)
            ++row;
        return row;
    }
    // Twice: rows that come into being on the way have their height a frame
    // later, and move what is above them.
    function goTo(message) {
        const go = () => {
            const view = tour.find("messages");
            view.stuck = false;
            view.positionViewAtIndex(holdingRow(idOf(message)), ListView.Center);
            view.stuck = view.fromEnd < view.near;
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
    function tapMessage(name, message) { return [...goTo(message), [() => { tour.tap(name, nthOf(name, idOf(message))); }, 350]]; }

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
            out.push(shot(name + String.fromCharCode(97 + i)), noOverflow(name + " " + i), check("files say how large they are: " + name + " " + i, () => filesSay(0)), [() => {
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

    // Whether there are so many files at least, and each has the line under its
    // name that says what it is or how its download goes.
    function filesSay(least) {
        const lines = [];
        for (let n = 0, item; (item = tour.find("file-button", n)); ++n)
            if (item.message.fileLine !== "")
                lines.push(item.message.file);
        const seen = count("file-line");
        if (seen !== lines.length || lines.length < least)
            console.warn("[tour]", seen, "lines under", lines.length, "files:", lines.join(", "));
        return seen === lines.length && lines.length >= least;
    }

    // The menu of a message, held under a finger, and one of its entries.
    function menuOf(message) { return [...goTo(message), [() => { tour.press("bubble", nthOf("bubble", idOf(message))); }, 1000], [() => { tour.release(); }, 400]]; }
    function entries() { const out = []; for (let n = 0, item; (item = tour.find("menu-entry", n)); ++n) out.push(item.text); return out; }
    function offers(what, english) {
        return check(what, () => {
            const there = entries(), wanted = english.map(text => T.of(text));
            if (String(there) === String(wanted))
                return true;
            console.warn("[tour]", there, "instead of", wanted);
            return false;
        });
    }
    function pick(english) { return [() => { tour.tap("menu-entry", entries().indexOf(T.of(english))); }, 500]; }
    // How many messages of the conversation say this, and the last of them.
    function rows(text) { let n = 0; for (let row = 0; row < every.count; ++row) n += every.objectAt(row).body === text; return n; }
    function saying(text) { for (let row = 0; row < every.count; ++row) if (every.objectAt(row).body === text) return every.objectAt(row); return null; }
    function newest() { return every.objectAt(0); }
    // What is chosen so far in the dialog for files.
    function chosen() { return String(Ui.host.files.item?.chosen ?? ""); }
    // It is a window of its own, and there is no window manager here to give
    // the keyboard back.
    function closeFiles() { return [() => { Ui.host.files.item.close(); Ui.host.requestActivate(); }, 300]; }
    // The entries of a menu that stays open.
    property var held: []

    // What can be done with a message, what goes out and what is found again.
    function messages() {
        const open = (chat, account) => [() => { App.openChat(account ?? "whatsapp-1", chat); }, 700];
        const photo = tour.option("PHOTO"), folder = photo.slice(0, photo.lastIndexOf("/") + 1);
        const offer = (...names) => [() => { Outgoing.offer(Outgoing.here(), names.map(name => App.fileUrl(folder + name)), false); }, 700];
        const view = () => tour.find("messages");
        const shows = message => nthOf("bubble", message) >= 0;
        const lit = () => view().sought;
        let before = 0;
        return [
            until(() => count("chat-row") >= 9), open("team"), until(() => view().count === 40), wait(300),

            // The menu, by who sent it and what it is.
            ...menuOf("m1"), shot("m01-menu"), offers("a text of somebody else", ["Reply", "Copy", "Forward", "Details", "Delete"]),
            check("its bubble stands out", () => Ui.marked === "m1" && shows("m1")), check("where the thumb is", () => (tour.find("menu-sheet") !== null) === root.narrow),
            tap("reaction-more"), check("any emoji", () => count("emoji-cell") > 20), shot("m02-emoji"),
            tap("emoji-field"), type("gato"), shot("m03-emoji-search"), tap("emoji-cell"), wait(200), check("it was given", () => !tour.find("emoji-cell") && Chat.menuOf("m1").mine === "😺"), ...goTo("m1"), shot("m04-reacted"),
            ...menuOf("m11"), offers("the user's own", ["Reply", "Copy", "Forward", "Edit", "Details", "Delete"]), pick("Details"), check("what is known of it", () => count("detail") >= 1), shot("m05-details"), tap("details-close"),
            ...menuOf("m3"), offers("a picture", ["Reply", "Copy", "Forward", "Save a copy…", "Open with another application", "Save to stickers", "Details", "Delete"]), shot("m06-picture"),
            pick("Save a copy…"), check("it starts where downloads go", () => /\/Downloads\/[^\/]+\.(png|jpe?g)$/.test(root.chosen())), closeFiles(), ...menuOf("m3"),
            pick("Save to stickers"), check("in which network", () => count("menu-entry") > 1 && tour.find("menu-back")), shot("m07-keep"), tap("menu-back"), check("and back", () => entries().length === 8), key(Qt.Key_Escape),
            check("a custom emoji is a sign", () => tour.find("custom-reaction")?.Accessible.name === T.of("Custom emoji") + " 3"), ...goTo("m3"), shot("m08-custom-emoji"),
            ...menuOf("m6"), check("nothing of one that was deleted", () => entries().length === 0),

            // Anything can answer a message, and is one row in the end.
            ...menuOf("m3"), pick("Reply"), check("the bar", () => tour.find("bar") !== null), shot("m09-reply"),
            tap("stickers"), until(() => tour.find("sticker-cell")), wait(300), [() => { before = view().count; }, 10], tapSticker(), wait(700), tap("stickers"),
            check("the sticker answers it", () => view().count === before + 1 && newest().quoteLeads === "m3" && newest().status === "read" && tour.find("bar") === null), shot("m10-sticker-answers"),
            ...menuOf("m13"), pick("Reply"), offer("photo.jpg"), check("the look before sending", () => tour.find("send-files") !== null), wait(300), shot("m11-preview"), check("the keyboard does not cover it", () => tour.find("send-words").activeFocus === !root.narrow), tap("send-words"), type("Aquí la tienes"), shot("m12-caption"), key(Qt.Key_Return), wait(900),
            check("the picture answers it, with its words", () => view().count === before + 2 && newest().quoteLeads === "m13" && newest().body === "Aquí la tienes" && tour.find("bar") === null), shot("m13-picture-answers"),
            // A picture that is quoted is shown small; a tap goes there.
            ...tapMessage("quote", "m13"), check("it went to the original", () => shows("m3") && lit() === "m3"), shot("m14-original"), wait(1300), check("the light goes", () => lit() === ""),

            // The text of a message, once more in the entry.
            tap("entry"), type("a medias"), ...menuOf("m11"), pick("Edit"), check("its text is in the entry", () => tour.find("entry").text === "Yo llevo la comida, y el café" && Chat.editing && !tour.find("attach")?.enabled), shot("m15-editing"),
            type(" y té"), enter(), until(() => messageOf("m11").body === "Yo llevo la comida, y el café y té"), check("it says so", () => messageOf("m11").edited && !Chat.editing), check("what was being written is back", () => tour.find("entry").text === "a medias"), [() => { tour.find("entry").clear(); }, 50], ...goTo("m11"), shot("m16-edited"),
            ...menuOf("m11"), pick("Delete"), check("for whom", () => count("ask-way") === 2), shot("m17-delete"), tap("ask-way", 1), until(() => messageOf("m11").kind === "deleted"), wait(200), ...goTo("m11"), shot("m18-deleted"),

            // Forwarded to a chat of another account.
            ...menuOf("m1"), pick("Forward"), check("everywhere there is", () => count("forward-row") > 4), shot("m19-forward"), tap("forward-field"), type("pabl"), check("found", () => count("forward-row") === 1), shot("m20-forward-search"), [() => { root.said = []; }, 10], tap("forward-row"), until(() => saidLast("Sent")), wait(100), shot("m21-forwarded"),
            open("pablo", "telegram-1"), check("it is there", () => rows("¿Quién se apunta a la ruta del sábado? Son unos 14 km, con parada para comer junto al río y vuelta antes de que anochezca.") === 1),

            // What did not leave.
            open("unsent"), until(() => view().count === 8), ...pages("n0-unsent-", 2),
            check("it is counted down", () => /8:\d\d$/.test(messageOf("local-6").waits)), check("or waits for the network", () => messageOf("local-5").waits === T.of("Waiting for connection")),
            ...menuOf("local-1"), offers("a text that did not leave", ["Try again", "Copy", "Details", "Delete"]), shot("n1-failed-menu"), key(Qt.Key_Escape),
            ...menuOf("local-3"), offers("one that cannot leave", ["Copy", "Details", "Delete"]), key(Qt.Key_Escape),
            ...menuOf("local-6"), offers("one that waits", ["Copy", "Details", "Delete"]), pick("Delete"), wait(200), check("it goes at once", () => rowOf("local-6") < 0 && !tour.find("ask-way")),
            [() => { root.held = Acts.entriesOf(Chat, "local-1"); }, 10], ...tapMessage("retry", "local-1"), until(() => rowOf("local-1") < 0), wait(200), check("sent, and one row, in its place", () => rows("Esto no salió") === 1 && rowOf(saying("Esto no salió").message) === rowOf("in") - 1), shot("n2-retried"),
            // The menu that was open since before it was sent: it is the other
            // side's too now, and there is nothing to try again.
            [() => { before = asked("resend"); root.held.find(entry => entry.text === T.of("Try again")).run(); }, 400], check("it is not sent twice", () => asked("resend") === before),
            [() => { root.held.find(entry => entry.text === T.of("Delete")).run(); }, 400], check("it asks for whom", () => count("ask-way") === 2 && rows("Esto no salió") === 1), key(Qt.Key_Escape), check("and nothing was deleted", () => !tour.find("ask-way") && rows("Esto no salió") === 1),
            ...menuOf("local-2"), offers("a voice message that did not leave", ["Try again", "Send as an audio file", "Save a copy…", "Open with another application", "Details", "Delete"]), shot("n3-voice-menu"), pick("Send as an audio file"), until(() => rowOf("local-2") < 0 && newest().kind === "audio" && newest().status === "read"), shot("n4-as-audio"),
            [() => { Chat.sendText("fail"); }, 700], tap("entry"), type("No te pierdas"), enter(), until(() => saying("No te pierdas")?.status === "failed"), wait(200), shot("n5-failed"), check("one row, with its reason", () => rows("No te pierdas") === 1 && tour.find("problem") !== null),
            ...tapMessage("retry", () => saying("No te pierdas").message), until(() => saying("No te pierdas").status === "read"), check("still one row", () => rows("No te pierdas") === 1),

            // Files on their way out: how far they are, and one that is stopped.
            tap("attach"), offers("what can be attached", ["Photos and videos", "File", "Audio"]), shot("o1-attach"), key(Qt.Key_Escape),
            [() => { Chat.sendText("slow"); }, 700], offer("photo.jpg"), tap("send-files-go"), until(() => newest().goesUp && newest().percent >= 25), shot("o2-goes-up"),
            check("it can be stopped", () => newest().stoppable && newest().kind === "image"), [() => { before = view().count; tour.tap("media-tile", nthOf("media-tile", newest().message)); }, 500],
            check("it stays, as one that was not sent", () => view().count === before && newest().status === "failed" && !newest().goesUp), shot("o3-stopped"), wait(600), check("and stays so", () => newest().status === "failed"),
            ...tapMessage("retry", () => newest().message), until(() => newest().status === "read"), check("sent after all, and one row", () => view().count === before),
            offer("photo.jpg", "tall.jpg", "clip.webm", "voice.ogg", "file.bin"), check("each with its name", () => count("send-card") >= 3 && Outgoing.count === 5), shot("o4-several"),
            tap("send-remove", 1), check("one less", () => Outgoing.count === 4), [() => { before = view().count; root.at0 = root.asked("send_media"); }, 10], tap("send-files-go"), until(() => view().count === before + 4 && newest().status === "read"), check("one row each, in order", () => newest().kind === "file" && asked("send_media") === root.at0 + 4 && !tour.find("send-files")), shot("o5-sent"),
            // What cannot be a voice message without a converter.
            offer("voice.ogg"), check("this one can be a voice message", () => Outgoing.sounds && Outgoing.voiceAllowed && tour.find("send-as-voice").enabled), tap("send-as-voice"), check("on", () => Outgoing.asVoice), shot("o6-voice"), tap("send-files-go"), until(() => newest().kind === "voice"),
            [() => { tour.write(folder + "song.mp3", "ID3 no sound at all"); }, 10], offer("song.mp3"), check("this one cannot", () => Outgoing.sounds && !tour.find("send-as-voice").enabled), shot("o7-no-converter"), closeDialog(), check("nothing was sent", () => newest().kind === "voice"),

            // What is not taken is offered again, with its words.
            [() => { Chat.sendText("refuse"); before = 0; }, 700], offer("photo.jpg", "tall.jpg"), tap("send-words"), type("Con sus palabras"), tap("send-files-go"), until(() => saidLast("Could not send the file")), wait(500),
            check("all of it is there", () => Outgoing.count === 2 && tour.find("send-words").text === "Con sus palabras" && count("send-card") === 2), shot("o8-again"), wait(3000), tap("send-files-go"), wait(900), check("and leaves this time", () => rows("Con sus palabras") === 1 && !tour.find("send-files")),

            // From the clipboard, and dropped.
            tap("entry"), [() => { tour.copyPicture(photo); }, 100], key(Qt.Key_V, Qt.ControlModifier), wait(300), check("a picture is looked at first", () => tour.find("send-files") !== null && Outgoing.looks), shot("p1-pasted"), closeDialog(),
            // Wherever the keyboard is.
            [() => { tour.copyFiles([folder + "file.bin"]); view().forceActiveFocus(); }, 100], key(Qt.Key_V, Qt.ControlModifier), wait(300), check("and so is a file", () => Outgoing.count === 1 && !Outgoing.looks), closeDialog(),
            tap("entry"), [() => { App.copy("un texto"); }, 100], key(Qt.Key_V, Qt.ControlModifier), check("a text is only written", () => tour.find("entry").text === "un texto" && !tour.find("send-files")), [() => { tour.find("entry").clear(); }, 50],
            [() => { tour.carry("drop-spot", [photo, folder + "tall.jpg"]); }, 300], check("where it goes", () => tour.find("drop-frame") !== null), shot("p2-dropping"), [() => { tour.letDrop(); }, 700], check("looked at first, too", () => Outgoing.count === 2 && !tour.find("drop-frame")), shot("p3-dropped"), closeDialog(),
            tap("entry"), type("Mira: "), [() => { tour.carryText("drop-spot", "un texto"); }, 300], check("a text is not sent: no frame", () => !tour.find("drop-frame")), [() => { tour.letDrop(); }, 400], check("it is written", () => tour.find("entry").text === "Mira: un texto" && !tour.find("send-files")), shot("p4-dropped-text"), [() => { tour.find("entry").clear(); }, 50],

            // Somebody who records, on both sides.
            [() => { Chat.sendText("recording"); }, 700], until(() => Chat.detail === T.fill("{} is recording a voice message…", "Envíos") || Chat.detail === T.of("Recording a voice message…")), shot("q1-recording"),
            tap("send"), wait(700), check("and is told that the user does", () => tour.read(tour.option("LOG")).includes('"voice": true')), tap("record-discard"), wait(300),
            check("and that it is over", () => /"active": false[^\n]*"voice": true/.test(tour.read(tour.option("LOG")))),

            // Everything that was sent here, by kinds.
            open("files"), tap("chat-menu"), offers("of a conversation", usual), shot("r1-chat-menu"), pick("Media"), until(() => count("media-look") > 8), wait(300), shot("r2-looks"),
            check("in order, with the composer away", () => Shared.looks !== null && !tour.find("send-files") && tour.find("media-look").message === "image-here"),
            tap("media-look", 0), check("seen large", () => viewing("image-here")), key(Qt.Key_Left), check("then the next of them", () => viewing("image-remote")), shot("r3-from-there"), key(Qt.Key_Escape), check("and back there", () => count("media-look") > 8),
            tap("media-tab", 1), check("files", () => count("shared-row") > 3), shot("r4-files"), tap("media-tab", 2), check("sounds", () => count("shared-row") > 3), shot("r5-sounds"),
            tap("play"), wait(700), shot("r6-plays"), [() => { Player.stop(); }, 100], tap("chat-back"), check("the messages again", () => !tour.find("media-tab") && tour.find("entry") !== null),
            tap("chat-menu"), pick("Keep the media of this conversation"), until(() => Chat.keepMedia), tap("chat-menu"), check("it says so", () => tour.find("menu-entry", 3).chosen), shot("r7-kept"), key(Qt.Key_Escape),

            // Looked for in the conversation, however far back it is.
            open("team"), [() => { before = asked("get_messages"); }, 10], tap("chat-menu"), pick("Search in this chat"), type("antiguo número 1"), until(() => count("found-row") > 5), wait(200), shot("s1-found"),
            check("the newest first", () => tour.find("found-row").excerpt.includes("<b>")),
            tap("found-row", 1), until(() => !Chat.hunting && lit() !== ""), check("it goes there", () => shows(lit()) && !tour.find("found-row") && asked("get_messages") > before), shot("s2-went"), wait(1500),
            tap("chat-menu"), pick("Search in this chat"), type("xyzzy"), until(() => tour.find("found-nothing")), shot("s3-nothing"), key(Qt.Key_Escape), check("closed", () => !tour.find("found-nothing") && tour.find("entry") !== null),

            // What the viewer offers of the file on show.
            open("files"), ...tapMessage("media-tile", "image-here"), tap("viewer-menu"), offers("of a file", ["Save a copy…", "Open with another application", "Delete from this device"]), shot("t1-viewer-menu"), pick("Delete from this device"), until(() => !tour.find("viewer-pages")), until(() => viewOf("image-here") === "remote"), ...goTo("image-here"), shot("t2-let-go"),

            // A network whose files answer nothing: the bar goes, and says so
            // by going.
            open("room", "matrix-1"), ...menuOf("a"), pick("Reply"), check("the bar", () => tour.find("bar") !== null), tap("stickers"), until(() => tour.find("sticker-cell")), wait(300), tapSticker(), wait(700),
            check("without a quote", () => newest().kind === "sticker" && newest().quoteLeads === "" && !tour.find("bar")),
        ];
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
            ...tapMessage("file-button", "file-remote"), until(() => viewOf("file-remote") === "failed"), check("it says why", () => saidUnreached("Could not download")), wait(100), shot("a2-failed"),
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

    // Photos: in both qualities, together, and one that gets a better copy. The
    // chat of them gets another id, and everything goes on.
    function photos() {
        const own = ["local-five", "five-1", "five-2", "five-3", "five-4"];
        const bubbles = message => { let n = 0; for (let i = 0, item; (item = tour.find("bubble", i)); ++i) n += item.message.message === message; return n; };
        const wrote = () => tour.find("entry").text;
        const last = () => newest().quality;
        const album = () => { for (let row = 0; row < every.count; ++row) if (every.objectAt(row).message.startsWith("new") && !every.objectAt(row).joined) return every.objectAt(row).parts; return []; };
        const atEnd = () => tour.find("messages").fromEnd < 1;
        const placeOfBubble = message => tour.find("bubble", nthOf("bubble", message)).mapToItem(null, 0, 0).y;
        const there = id => listed().filter(chat => chat === id).length;
        let before = 0, name = "";
        // Of what is looked at, by a pixel at most.
        const unmoved = message => {
            const now = placeOfBubble(message);
            if (Math.abs(now - before) <= 1)
                return true;
            console.warn("[tour]", message, "went from", before, "to", now);
            return false;
        };
        return [
            until(() => count("chat-row") >= 9), [() => { App.openChat("whatsapp-1", "photos"); }, 700], until(() => rowOf("eight-1") >= 0), wait(300),
            [() => { Chat.loadOlder(true); }, 500], until(() => rowOf("said") >= 0),
            check("what was sent together is together", () => messageOf("four-1").parts.length === 4 && messageOf("four-4").joined && messageOf("two-1").parts.length === 2 && messageOf("eight-1").parts.length === 8),
            check("somebody else's words part them", () => rowOf("three-1") < rowOf("between") && rowOf("between") < rowOf("two-2") && !messageOf("between").joined),
            check("only the better one says so", () => messageOf("own-hd").quality === "hd" && messageOf("far-hd").quality === "hd" && messageOf("plain").quality !== "hd"),
            ...pages("e0-photos-", 6),
            // Each part by itself.
            ...goTo("four-1"), shot("e1-four"), ...tapMessage("media-tile", "four-2"), until(() => viewOf("four-2") === "here"), ...tapMessage("media-tile", "four-3"), until(() => viewOf("four-3") === "remote"),
            check("only that one is stopped", () => asked("cancel_transfer") === 1 && viewOf("four-4") === "failed"), wait(200), shot("e2-four-changed"),
            ...goTo("four-3"), [() => { tour.press("media-tile", nthOf("media-tile", "four-3")); }, 1000], [() => { tour.release(); }, 400], check("its own menu", () => entries().length > 0), shot("e3-menu-of-a-part"), key(Qt.Key_Escape),
            ...tapMessage("file-button", "paper-2"), until(() => viewOf("paper-2") === "here"), wait(200), check("each file says how large it is", () => filesSay(3)), shot("e4-files"),

            // The viewer turns through it, and through all that is not in sight.
            ...tapMessage("media-tile", "eight-3"), until(() => viewing("eight-3")), wait(300), shot("e5-third-part"),
            key(Qt.Key_Left), check("the second one", () => viewing("eight-2")), key(Qt.Key_Left), check("the first, with its words", () => viewing("eight-1")), key(Qt.Key_Left), check("then the album before", () => viewing("both-2")),
            [() => { tour.key(Qt.Key_Right, 0); }, 300], [() => { tour.key(Qt.Key_Right, 0); }, 300], [() => { tour.key(Qt.Key_Right, 0); }, 300], [() => { tour.key(Qt.Key_Right, 0); }, 300], check("and back", () => viewing("eight-4")), key(Qt.Key_Escape),
            ...tapMessage("media-tile", "eight-6"), until(() => viewing("eight-6")), check("the first of those that are not in sight", () => page().current), key(Qt.Key_Right), check("they are there", () => viewing("eight-7")), wait(300), shot("e6-not-in-sight"), key(Qt.Key_Escape),
            ...tapMessage("media-tile", "own-hd"), until(() => viewing("own-hd")), wait(300), shot("e7-better"), key(Qt.Key_Escape),

            // A better copy takes the place of the first, in the same bubble.
            [() => { tour.find("messages").toEnd(); }, 300], say("hd"), until(() => last() === "standard"), wait(300), shot("e8-first-copy"), [() => { before = count("bubble"); name = newest().message; }, 10],
            until(() => last() === "hd"), wait(300), check("it is the same one", () => newest().message === name && count("bubble") === before && atEnd()), shot("e9-better-copy"),
            // Those that come one by one join, at the end and above it.
            say("album 3"), until(() => newest().kind === "image" && newest().message.startsWith("new")), wait(100), shot("ea-first-of-three"), until(() => newest().message.endsWith("-3")), wait(300),
            check("one bubble", () => messageOf(newest().message.replace("-3", "-1")).parts.length === 3 && bubbles(newest().message.replace("-3", "-1")) === 1), check("the end is in sight", () => atEnd()), shot("eb-three"),
            say("part"), until(() => album().length === 4), wait(300), check("the end stays in sight", () => atEnd()), shot("ec-one-more"),
            // One that comes late, far below what is looked at.
            say("Muy buenas"), until(() => saying("Muy buenas") !== null), say("part"), ...goTo("both-1"), [() => { before = placeOfBubble("both-1"); }, 10], check("the end is out of sight", () => !atEnd()),
            until(() => every.count > 0 && album().length === 5), wait(300), check("nothing that is looked at moves", () => unmoved("both-1")), shot("ed-late-part"),

            // Large words.
            [() => { Theme.set("text_percent", 200); }, 400], ...pages("ee-large-", narrow ? 9 : 5), [() => { Theme.set("text_percent", 100); }, 300],

            // The chat gets another id. What is written and what is in sight stay.
            [() => { tour.find("messages").toEnd(); }, 300], ...leaveChat(), check("it is there once", () => there("photos") === 1), shot("ef-list-before"), [() => { App.openChat("whatsapp-1", "photos"); }, 700],
            tap("entry"), type("Aún no lo he enviado"), say("rename Sierra 2026"), ...goTo("four-1"), [() => { before = placeOfBubble("four-1"); }, 10], check("not yet", () => Chat.chat === "photos"), shot("eg-before"),
            // The service lets go of what is on its way there.
            [() => { Chat.fetch("four-3"); }, 100], check("it is on its way", () => viewOf("four-3") === "waiting" && lastAsked("fetch_media").chat === "photos"),
            until(() => Chat.chat === "photos+"), wait(600), check("under another name", () => Chat.name === "Sierra 2026"),
            check("nothing moved", () => unmoved("four-1")), check("nor was lost", () => wrote() === "Aún no lo he enviado"),
            until(() => viewOf("four-3") === "here"), check("it was asked for there", () => lastAsked("fetch_media").chat === "photos+"), shot("eh-after"),
            enter(), until(() => saying("Aún no lo he enviado")?.status === "read"), check("it is sent there", () => lastAsked("send_text").chat === "photos+" && rows("Aún no lo he enviado") === 1),
            // Again, while the viewer is open.
            say("rename Sierra y mar"), ...tapMessage("media-tile", "eight-3"), until(() => viewing("eight-3")), check("still the one before", () => Chat.chat === "photos+"), until(() => Chat.chat === "photos++"), wait(600),
            check("the same picture", () => viewing("eight-3")), shot("ei-viewer-after"), key(Qt.Key_Left), check("and those around it", () => viewing("eight-2")), key(Qt.Key_Escape),
            ...leaveChat(), check("still once", () => there("photos") + there("photos+") === 0 && there("photos++") === 1), shot("ej-list-after"),
        ];
    }

    // The nth of the links in what a message says, at its middle as seen from
    // the middle of that text.
    function linkSpot(message, link) {
        const text = tour.find("words", nthOf("words", message));
        for (let y = 4; y < text.height; y += 4)
            for (let x = 2; x < text.width; x += 4)
                if (text.linkAt(x, y) === link)
                    return Qt.point(x + 12 - text.width / 2, y + 4 - text.height / 2);
        console.warn("[tour] there is no", link, "in", text.text);
        return null;
    }
    function toLink(message, link) { return [...goTo(message), [() => { const at = linkSpot(message, link); tour.off(at.x, at.y); }, 10]]; }
    // What went to the browser so far, which is not there.
    function opened(link) { return tour.read(tour.option("SAID")).split('would open "' + link + '"').length - 1; }
    function openedAll() { return tour.read(tour.option("SAID")).split("would open ").length - 1; }
    // The face beside a message, if it has one.
    function faceOf(message) {
        for (let n = 0, item; (item = tour.find("face", n)); ++n)
            if (item.parent.parent.message === message)
                return item;
        return null;
    }

    // What is inside a bubble: who it is from, what it quotes, its files with
    // their words, what others gave it, and where its links lead.
    function bubbles() {
        const lake = "https://example.org/lago?dia=sábado&hora=8";
        const places = ids => ids.map(id => messageOf(id).place).join(" ");
        const words = message => tour.find("words", nthOf("words", message));
        const bubble = message => tour.find("bubble", nthOf("bubble", message));
        const ownerOf = item => { while (item && item.message?.message === undefined) item = item.parent; return item?.message.message ?? ""; };
        const pills = message => { const out = []; for (let n = 0, item; (item = tour.find("reaction", n)); ++n) if (ownerOf(item) === message) out.push(n); return out; };
        const mine = (message, emoji) => messageOf(message).reactions.some(one => one.emoji === emoji && one.mine);
        const tapPill = (message, nth) => [...goTo(message), [() => { tour.tap("reaction", pills(message)[nth]); }, 400]];
        const below = message => bubble(message).mapToItem(null, 0, 0).y;
        let before = 0, apart = 0;
        return [
            until(() => count("chat-row") >= 8), pickChat("lake", true), lift(), wait(500), check("a finger opens a chat, and not its menu", () => Chat.chat === "lake" && entries().length === 0), until(() => rowOf("l1") >= 0), until(() => messageOf("l1").face !== ""), wait(300),
            // Which belong together, and whose face is beside the last of them.
            check("groups", () => places(["l1", "l2", "l3", "l4", "l5", "l6", "l7", "l8", "l9"]) === "first middle last single first last first last single"),
            check("a pause and an album", () => places(["l11", "l12", "views-1", "papers-1", "l18"]) === "last first first last single"),
            check("one colour for each", () => messageOf("l1").senderColor === messageOf("l3").senderColor && messageOf("l1").senderColor !== messageOf("l4").senderColor && messageOf("l7").senderColor === -1),
            ...goTo("l2"), check("one face for a group", () => !faceOf("l1") && !faceOf("l2") && faceOf("l3") && !faceOf("l7")),
            check("beside its bubble, at the bottom", () => { const face = faceOf("l3"), at = face.mapToItem(bubble("l3"), 0, 0); return at.x + face.width === -6 && at.y + face.height === bubble("l3").height && face.path !== ""; }),
            check("the others leave room for it", () => bubble("l1").mapToItem(null, 0, 0).x === bubble("l3").mapToItem(null, 0, 0).x),
            check("what looks like markup is a text", () => words("l2").text === messageOf("l2").body && words("l2").textFormat === Text.PlainText && words("l3").textFormat === Text.StyledText), shot("g0-faces"),
            ...goTo("l6"), shot("g1-reactions"), check("a picture without a face has the letters", () => faceOf("l6").path === ""),
            ...goTo("l7"), check("the colour of who is quoted", () => messageOf("l7").quoteColor === messageOf("l5").senderColor && messageOf("l10").quoteColor === -1), shot("g2-quotes"),
            ...goTo("l12"), check("also of one that is not here", () => messageOf("l12").quoteColor === messageOf("l10").senderColor), shot("g3-quote-from-afar"),
            ...goTo("l15"), check("a file says how large it is", () => filesSay(1)), shot("g4-files"),
            // Also when the conversation was out of sight meanwhile.
            ...leaveChat(), pickChat("lake"), until(() => rowOf("l15") >= 0), ...goTo("l15"), wait(300), check("and still does", () => filesSay(1)), shot("g4b-files-again"),
            ...goTo("papers-1"), check("each with its words", () => count("part-words") >= 2), shot("g5-albums"),
            ...pages("g6-lake-", 7),

            // A link opens, once; what is around it does not.
            ...toLink("l3", lake), [() => { tour.tap("words", nthOf("words", "l3")); }, 300], check("the link as it was written", () => opened(lake) === 1),
            wait(700), ...toLink("l3", "http://example.org/plano"), [() => { const at = linkSpot("l3", "http://example.org/plano"); tour.tap("words", nthOf("words", "l3")); tour.off(at.x, at.y); tour.tap("words", nthOf("words", "l3")); }, 600],
            check("two taps open it once", () => opened("http://example.org/plano") === 1 && Chat.reply.id === undefined),
            // With a finger, which can also stay on it, pull it or scroll.
            wait(700), ...toLink("l3", lake), [() => { tour.pull("words", 0, 0, nthOf("words", "l3")); }, 250], lift(), check("a finger opens it, and nothing else", () => opened(lake) === 2 && entries().length === 0),
            wait(700), ...toLink("l3", lake), [() => { tour.pull("words", 0, 0, nthOf("words", "l3")); }, 1200], lift(), check("one that stays gets the menu", () => entries().length > 0 && opened(lake) === 2), key(Qt.Key_Escape),
            ...toLink("l3", lake), [() => { tour.pull("words", 100, 0, nthOf("words", "l3")); }, 300], check("it goes along, with its face", () => bubble("l3").mapToItem(faceOf("l3"), 0, 0).x === 38), shot("g7-pulled"), lift(),
            check("pulling answers it", () => Chat.reply.id === "l3" && opened(lake) === 2), [() => { Chat.replyTo(""); }, 200],
            ...toLink("l3", lake), [() => { tour.pull("words", 0, 60, nthOf("words", "l3")); }, 300], lift(), check("scrolling opens nothing", () => opened(lake) === 2),
            ...goTo("l2"), [() => { before = openedAll(); tour.tap("words", nthOf("words", "l2")); }, 300], check("nor what is no link", () => openedAll() === before),

            // A tap on what others gave.
            ...tapPill("l4", 0), until(() => mine("l4", "👍")), check("the one before went", () => !mine("l4", "❤️") && messageOf("l4").reactions.length === 1), wait(100), shot("g8-reacted"),
            ...tapPill("l4", 0), until(() => !mine("l4", "👍")), check("and it is taken back", () => lastAsked("react").emoji === "" && messageOf("l4").reactions[0].count === 2),
            ...tapPill("views-1", 0), check("the part that has it", () => lastAsked("react").message === "views-2"),
            ...tapPill("papers-1", 0), check("and so in one of files", () => lastAsked("react").message === "papers-3" && lastAsked("react").emoji === "👍"),
            ...goTo("l6"), check("large enough for a finger, and none over another", () => { const all = pills("l6").map(n => tour.find("reaction", n)); return all.length === 8 && all.every(one => one.containmentMask.height >= 44); }),

            // Where links lead: only once the user wants to know.
            ...goTo("l3"), wait(400), check("nobody was asked", () => asked("link_preview") === 0 && count("link-card") === 0),
            act("settings"), until(() => Settings.known), ...turnTo("privacy"), reveal("privacy.link_previews"), shot("g9-privacy"), check("off at first", () => rowOn("privacy.link_previews").on === false),
            tap("privacy.link_previews"), wait(200), check("on", () => Settings.value("privacy.link_previews") === true && changed("privacy.link_previews", true)), closeAll(),
            until(() => (messageOf("l3").card?.title ?? "") !== ""), wait(400), check("as it was written, once", () => lastAsked("link_preview").url === lake && tour.find("link-card", nthOf("link-card", "l3")) !== null), ...goTo("l3"), shot("ga-link-card"), noOverflow("a link card"),
            wait(700), [() => { before = opened(lake); tour.tap("link-card", nthOf("link-card", "l3")); }, 300], check("a tap on it opens what was written", () => opened(lake) === before + 1),
            wait(700), [() => { tour.pull("link-card", 0, 70, nthOf("link-card", "l3")); }, 300], lift(), ...goTo("l3"), [() => { tour.pull("link-card", 100, 0, nthOf("link-card", "l3")); }, 300], lift(),
            check("neither scrolling nor pulling does", () => opened(lake) === before + 1 && Chat.reply.id === "l3"), [() => { Chat.replyTo(""); }, 200],
            ...goTo("l3"), [() => { tour.pull("link-card", 0, 0, nthOf("link-card", "l3")); }, 1200], lift(), check("it has the menu of its message", () => entries().length > 0 && opened(lake) === before + 1), key(Qt.Key_Escape),
            // One that a page covers is not on screen.
            ...chatMenu(), pick("Search in this chat"), ...goTo("l11"), wait(600), check("not while something is over it", () => asked("link_preview") === 1 && lastAsked("link_preview").url === lake), tap("chat-back"),
            ...goTo("l11"), until(() => (messageOf("l11").card?.title ?? "") !== ""), wait(300), shot("gb-small-card"),
            // What is known is not asked for again, nor what nothing came of.
            ...goTo("l3"), wait(600), ...goTo("l11"), wait(600), [() => { before = asked("link_preview"); }, 10], ...goTo("l3"), wait(600), ...goTo("l11"), wait(600), check("each once", () => asked("link_preview") === before && before === 2),
            // The one of a caption is not shown.
            ...goTo("l6"), wait(600), check("only that of a text", () => asked("link_preview") === before && !messageOf("l6").card),
            act("settings-page", "privacy"), wait(200), tap("privacy.link_previews"), wait(200), closeAll(), ...goTo("l3"), check("they go with the setting", () => count("link-card") === 0 && !messageOf("l3").card),
            act("settings-page", "privacy"), wait(200), tap("privacy.link_previews"), wait(200), closeAll(), ...goTo("l3"), until(() => count("link-card") > 0), check("and come back without a question", () => asked("link_preview") === before),
            [() => { tour.find("messages").toEnd(); }, 500], shot("gc-end"),

            // Large words.
            [() => { Theme.set("text_percent", 200); }, 400], ...pages("gd-large-", narrow ? 14 : 8), [() => { Theme.set("text_percent", 100); }, 300],

            // A service that goes away takes no card with it.
            ...goTo("l3"), [() => { apart = below("l4") - below("l3"); root.reloads = 0; Chat.sendText("restart"); }, 10], until(() => !Settings.known), ...goTo("l3"),
            check("nothing moves without it", () => count("link-card") > 0 && below("l4") - below("l3") === apart), shot("gd2-without-the-service"), until(() => root.reloads === 1 && Settings.known), wait(600), ...goTo("l3"),
            check("nor is it asked for them again", () => count("link-card") > 0 && asked("link_preview") === before),

            // In a channel nobody has a face.
            ...leaveChat(), [() => { App.openChat("telegram-1", "refuge"); }, 700], until(() => rowOf("r2") >= 0), check("no faces", () => !Chat.faces && count("face") === 0 && count("sender") > 0), wait(700), shot("ge-channel"),
            check("known from the other chat", () => asked("link_preview") === before + 1),
        ];
    }

    // What a conversation looks like as a whole: which messages belong together,
    // when they were sent and how far they got, and what is behind them.
    function groups() {
        const view = () => tour.find("messages"), chip = () => tour.find("day-chip");
        const bubble = message => tour.find("bubble", nthOf("bubble", message));
        const inside = (name, message) => { const n = nthOf(name, message); return n < 0 ? null : tour.find(name, n); };
        const top = message => bubble(message).mapToItem(null, 0, 0).y;
        const between = (above, below) => top(below) - top(above) - bubble(above).height;
        const corners = message => { const one = bubble(message); return [one.topLeftRadius, one.topRightRadius, one.bottomLeftRadius, one.bottomRightRadius].join(" "); };
        const places = ids => ids.map(id => messageOf(id).place).join(" ");
        const sign = message => inside("delivery", message)?.Accessible.name ?? "";
        const says = message => inside("stamp-text", message)?.text ?? "";
        // Whether the time is in the last line of the words, and not on them.
        const trails = message => {
            const words = inside("words", message), stamp = inside("stamp-text", message);
            const at = stamp.mapToItem(words, 0, 0);
            return at.x >= words.last + 4 && at.y + stamp.height <= words.height + 1 && at.y >= words.height - 24;
        };
        const names = ["System", "Ocean", "Forest", "Sunset", "Grape", "Rose", "Sand", "Solid"];
        const set = (key, value) => [() => { Theme.set(key, value); }, 250];
        // Whether all of something is on a ground of its own.
        const covered = (name, message, plate) => {
            const one = inside(name, message), under = inside(plate, message), at = one.mapToItem(under, 0, 0);
            return under.visible && Qt.colorEqual(under.color, Theme.plate) && at.x >= 0 && at.y >= 0 && at.x + one.width <= under.width && at.y + one.height <= under.height;
        };
        // Whether a day of so long ago is told with its year, which it is only
        // when that is another one than now.
        const dated = (message, ago) => {
            const now = new Date(), then = new Date(now.getFullYear(), now.getMonth(), now.getDate() - ago);
            return /20\d\d/.test(messageOf(message).day) === (then.getFullYear() !== now.getFullYear());
        };
        // Every theme on what has a bit of everything.
        const themes = tone => names.reduce((all, name, i) => all.concat([[() => { Theme.applyPreset(name); }, 250], shot("n1-" + tone + "-" + (i + 1) + "-" + name.toLowerCase())]), [scheme(tone)])
            .concat([[() => { Theme.applyPreset("System"); }, 250]]);
        const today = ["d0-1", "d0-2", "d0-3", "d0-4", "d0-5", "d0-6", "d0-7", "d0-8", "d0-9"];
        let tile = null, before = 0, wide = 0;
        return [
            until(() => count("chat-row") >= 8), pickChat("dinner"), until(() => rowOf("d400-1") >= 0), wait(400),
            check("which belong together", () => places(today) === "first middle last first last first middle last single"),
            ...goTo("d0-5"), check("closer than the others", () => between("d0-1", "d0-2") === 2 && between("d0-2", "d0-3") === 2 && between("d0-3", "d0-4") === 8 && between("d0-7", "d0-8") === 2),
            check("whose they are, once", () => inside("sender", "d0-1") !== null && inside("sender", "d0-2") === null && inside("sender", "d0-4").text === "Bruno" && inside("sender", "d0-5") === null),
            check("the corners between them", () => corners("d0-1") === "16 16 6 16" && corners("d0-2") === "6 16 6 16" && corners("d0-3") === "6 16 2 16" && corners("d0-7") === "16 6 16 6" && corners("d0-8") === "16 6 16 2" && corners("d0-9") === "16 16 2 16"),
            check("only the last one has the time", () => says("d0-1") === "" && says("d0-3") !== "" && says("d0-6") === "" && says("d0-8") !== ""),
            check("one that was changed says so all the same", () => says("d0-2") === T.of("edited")),
            check("in the last line, where there is room", () => trails("d0-3") && trails("d0-9") && bubble("d0-3").height < 40),
            check("nor on words that are read from the right", () => { const words = inside("words", "d0-13"); return words === null || words.effectiveHorizontalAlignment === Text.AlignRight; }),
            check("what became of the last one is what became of all, unless it is not", () => sign("d0-6") === T.of("Read") && sign("d0-7") === T.of("Read") && sign("d0-8") === T.of("Delivered")),
            check("the pattern", () => tour.find("chat-pattern").source.toString() === "image://pattern/dots/" + (Theme.dark ? "dark" : "light")),
            scheme("dark"), shot("n0-dark"), scheme("light"), shot("n0-light"),
            ...themes("light"), ...themes("dark"),

            // The end, with all that can become of a message.
            [() => { view().toEnd(); }, 400], check("each its own", () => sign("d0-10") === T.of("Delivered") && sign("d0-11") === T.of("Not sent") && sign("d0-12") === T.of("Sent")),
            check("under a sticker it has a ground", () => tour.find("stamp-plate") !== null), shot("n2-end-dark"), scheme("light"), shot("n2-end-light"),
            // And so has all that is told of one.
            set("pattern", "doodles"), ...goTo("d1-7"), check("who it is from", () => covered("sender", "d1-6", "plate")), check("why it did not leave", () => covered("retry", "d1-7", "problem-plate") && covered("problem", "d1-7", "problem-plate")),
            check("and what it waits for", () => covered("waits", "d1-8", "plate") && inside("problem-plate", "d1-8") === null), noOverflow("stickers"), shot("n2a-stickers-light"), scheme("dark"), shot("n2a-stickers-dark"),
            set("background", "#ff6699"), shot("n2b-stickers-pink"), ...goTo("d1-6"), shot("n2c-sticker-of-another"), set("background", undefined), set("pattern", "dots"), scheme("light"),

            // Of which day they are, as long as it is scrolled.
            check("not before", () => chip() === null), ...goTo("d3-3"), wait(300),
            [() => { before = tour.find("chat-pattern").mapToItem(null, 0, 0).y; tour.pull("messages", 0, 90); }, 260], check("while it is", () => chip()?.shown), shot("n3-day-light"), lift(),
            check("and what is behind stays", () => tour.find("chat-pattern").mapToItem(null, 0, 0).y === before), wait(2200), check("gone again", () => chip() === null),
            scheme("dark"), [() => { tour.pull("messages", 0, 60); }, 260], shot("n3-day-dark"), lift(), wait(2200),
            ...goTo("d400-2"), wait(300), shot("n3a-days"), ...goTo("d9-2"), wait(300), shot("n3b-days"), ...goTo("d1-3"), wait(300), shot("n3c-days"),
            check("what each is called", () => messageOf("d1-1").day === T.of("Yesterday") && messageOf("d0-1").day === T.of("Today") && dated("d9-1", 9) && dated("d400-1", 400) && !/\d/.test(messageOf("d3-1").day)),

            // The choices, on their page.
            ...goTo("d0-5"), act("appearance"), wait(200), shot("n4-appearance"), noOverflow("the page"), reveal("pattern"), shot("n4a-pattern"), tap("pattern", 2), check("others", () => Theme.pattern === "doodles"), closeAll(), shot("n5-doodles-dark"), scheme("light"), shot("n5-doodles-light"),
            act("appearance"), reveal("pattern"), tap("pattern", 0), closeAll(), check("none", () => tour.find("chat-pattern") === null), shot("n5a-none-light"), scheme("dark"), shot("n5a-none-dark"), set("pattern", "dots"),
            act("appearance"), reveal("time-always"), tap("tails", 1), check("drawn", () => Theme.drawnTails && Theme.pattern === "dots"), shot("n4b-messages"), closeAll(), check("one for a group", () => inside("tail", "d0-3") !== null && inside("tail", "d0-2") === null && corners("d0-3") === "6 16 0 16"), shot("n6-tails-dark"), scheme("light"), shot("n6-tails-light"),
            ...goTo("d1-3"), shot("n6a-tails"), [() => { view().toEnd(); }, 400], shot("n6b-tails-end"), set("tails", undefined),
            ...goTo("d0-5"), act("appearance"), reveal("time-always"), tap("time-always"), check("on", () => Theme.timeAlways), closeAll(), ...goTo("d0-5"), check("each has it", () => ["d0-1", "d0-2", "d0-6"].every(id => /\d:\d\d$/.test(says(id)))), shot("n7-time-light"), scheme("dark"), shot("n7-time-dark"), set("time_always", undefined),

            // A picture instead of all that.
            [() => { Theme.set("wallpaper", tour.option("PHOTO")); }, 400], ...goTo("d0-5"), check("no pattern over it", () => tour.find("chat-pattern") === null), shot("n8-picture-dark"), scheme("light"), shot("n8-picture-light"), [() => { view().toEnd(); }, 400], shot("n8a-picture-end"),
            act("appearance"), reveal("pattern"), check("it says so", () => !tour.find("pattern-row").enabled), shot("n8b-row-that-waits"), closeAll(), set("wallpaper", undefined),

            // Whatever the size of the words and the corners.
            set("text_percent", 200), ...goTo("d0-5"), shot("n9-large"), noOverflow("large words"), ...goTo("d1-7"), shot("n9-large-stickers"), noOverflow("large words under a sticker"), set("text_percent", 80), ...goTo("d0-5"), shot("n9a-small"), set("text_percent", undefined),
            set("radius", 28), ...goTo("d0-5"), shot("n9b-round"), ...goTo("d9-2"), shot("n9c-round-picture"), set("radius", 0), ...goTo("d0-5"), check("square", () => corners("d0-1") === "0 0 0 0"), shot("n9d-square"), set("radius", undefined),

            // One that is sent goes on where the last one ended.
            [() => { view().toEnd(); }, 300], say("Voy"), until(() => newest()?.body === "Voy"), say("Ya estoy"), until(() => newest()?.body === "Ya estoy"), wait(700),
            check("they are two", () => messageOf(newest().message).place === "last" && every.objectAt(1).place === "first" && between(every.objectAt(1).message, newest().message) === 2), shot("na-sent"),
        ];
    }

    // The same with the demo account: a link that is told of, and what waits.
    function sends() {
        const open = chat => [() => { App.openChat("demo-1", chat); }, 900];
        return [
            wait(900), ...linkDemo(), wait(1200),
            open("luis"), until(() => rowOf("demo-link") >= 0), ...goTo("demo-link"), wait(500), check("no card", () => count("link-card") === 0), shot("h0-link"),
            act("settings"), until(() => Settings.known), ...turnTo("privacy"), reveal("privacy.link_previews"), tap("privacy.link_previews"), wait(300), closeAll(),
            ...goTo("demo-link"), until(() => messageOf("demo-link").card?.link === "https://example.org/"), wait(300), noOverflow("the card"), shot("h1-link-card"),
            open("family"), until(() => !Chat.loading), wait(300), check("faces", () => Chat.faces && count("face") > 0), shot("h2-group"),
            // One of each that is on its way, as tests/daemon_smoke.py leaves them.
            ...leaveChat(), open("ana"), until(() => rowOf("local-demo-uploading") >= 0 && rowOf("local-demo-failed") >= 0 && rowOf("local-demo-waiting") >= 0), [() => { tour.find("messages").toEnd(); }, 500],
            check("one failed", () => messageOf("local-demo-failed").status === "failed"), noOverflow("what waits"), shot("h3-sends"), ...goTo("local-demo-failed"), shot("h4-failed"), ...goTo("local-demo-waiting"), shot("h5-waits"),
            ...leaveChat(), open("luis"), say("/wait 30"), until(() => newest().waits !== ""), wait(300), shot("h6-wait"),
            // The account of a chat that waits goes on, unless it has no connection.
            ...leaveChat(), open("family"), say("/offline 20"), until(() => Chat.detail === T.of("Offline") && newest().waits === T.of("Waiting for connection")), say("Luego os cuento"), until(() => newest().body === "Luego os cuento"), wait(300), shot("h7-offline"),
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
            [() => { root.said = []; Recorder.start(); }, 200], [() => { Recorder.send(); }, 200], check("too short", () => saidLast("Recording too short") && Recorder.look !== "kept" && asked("send_media") === 0), shot("v9b-too-short"), wait(3000),
            tap("bar-close"),

            // Large text.
            [() => { Theme.set("text_percent", 200); }, 400], ...pages("va-large-", narrow ? 7 : 5), [() => { Theme.set("text_percent", 100); }, 300],
        ];
    }

    // The button of the tabs or of the accounts for one of them, by its id.
    function placeOf(name, id) {
        for (let n = 0, item; (item = tour.find(name, n)); ++n)
            if (item.key === id)
                return n;
        return -1;
    }
    function pickTab(id) { return [() => { tour.tap("network-tab", placeOf("network-tab", id)); }, 300]; }
    function pickAccount(id) { return [() => { tour.tap("account-tab", placeOf("account-tab", id)); }, 300]; }
    // The rows of the list, from the top. Those it keeps to use again are not
    // in it, and `find` cannot tell.
    function chatRows() {
        const view = tour.find("chats"), out = [];
        for (let n = 0, item; view && n < view.count; ++n)
            if ((item = view.itemAtIndex(n)))
                out.push(item);
        return out;
    }
    function listed() { return chatRows().map(row => row.chat); }
    function seen(...chats) { return listed().join() === chats.join(); }
    function has(item, name) {
        if (item.objectName === name)
            return item.visible;
        for (let n = 0; n < item.children.length; ++n)
            if (has(item.children[n], name))
                return true;
        return false;
    }
    // How many of them have a part.
    function having(name) { return chatRows().filter(row => has(row, name)).length; }
    // `finger`: it is still down after it.
    function pickChat(id, finger) {
        const pick = n => { if (finger) tour.pull("chat-row", 0, 0, n); else tour.tap("chat-row", n); };
        return [() => {
            const row = chatRows().find(row => row.chat === id);
            for (let n = 0, item; (item = tour.find("chat-row", n)); ++n)
                if (item === row)
                    return void pick(n);
            return false;
        }, finger ? 250 : 700];
    }
    // Whether the chosen one is in sight, with what follows it beside it.
    function inSight(name, id) {
        const item = tour.find(name, placeOf(name, id)), line = item?.parent.parent.parent;
        const x = item ? item.mapToItem(line, 0, 0).x : -1;
        return x >= 0 && x + item.width <= line.width - line.parent.keptWidth;
    }
    // Whether all of a toggle can be seen and touched where it is.
    function atHand(name) {
        const item = tour.find(name), line = item.parent.parent.parent, x = item.mapToItem(line, 0, 0).x;
        return item.current && x >= 0 && x + item.width <= line.width;
    }
    function fingers(name) {
        for (let n = 0, item; (item = tour.find(name, n)); ++n)
            if (item.width < 44 || item.height < 44)
                return false;
        return tour.find(name) !== null;
    }

    function chatNamed(id) { return chatRows().find(row => row.chat === id) ?? null; }
    // The menu of a chat of the list: with a finger, or with a mouse.
    function menuOfChat(id) {
        const nth = () => {
            for (let n = 0, item; (item = tour.find("chat-row", n)); ++n)
                if (item.chat === idOf(id))
                    return n;
            return -1;
        };
        return [
            [() => {
                const view = tour.find("chats");
                for (let n = 0; n < Chats.rowCount(); ++n)
                    if (Chats.data(Chats.index(n, 0), chatRole) === idOf(id)) {
                        view.positionViewAtIndex(n, ListView.Contain);
                        return;
                    }
                return false;
            }, 200],
            ...(narrow ? [[() => { tour.press("chat-row", nth()); }, 1000], [() => { tour.release(); }, 400]] : [[() => { tour.tapOther("chat-row", nth()); }, 500]]),
            check("large enough for a finger", () => fingers("menu-entry") && Ui.about.endsWith("\n" + idOf(id))),
        ];
    }
    readonly property int chatRole: Qt.UserRole + 2
    // What was asked for the last time with this method.
    function lastAsked(method) {
        const lines = tour.read(tour.option("LOG")).split("\n").filter(line => line.includes('"method": "' + method + '"'));
        const last = lines[lines.length - 1];
        return last ? JSON.parse(last.slice(last.indexOf("{"))) : null;
    }
    function questionSays() { return Ui.host.asker.opened ? [Ui.host.asker.question.title, Ui.host.asker.body].join("\n") : ""; }

    // The page about a chat, in the three places it has: who it is or who is in
    // it, what can be done there, the links, and what is lost at its end.
    function nthTitled(name, title) {
        for (let n = 0, item; (item = tour.find(name, n)); ++n)
            if (item.title === title)
                return n;
        return -1;
    }
    function memberRow(title) { return tour.find("member", nthTitled("member", title)); }
    function tapMember(title) {
        return [[() => {
            const page = tour.find("details-page");
            if (nthTitled("member", title) < 0)
                return false;
            page.contentY = Math.max(0, Math.min(memberRow(title).mapToItem(page.contentItem, 0, 0).y - page.height / 3, page.contentHeight - page.height));
        }, 300], [() => { tour.tap("member", nthTitled("member", title)); }, 500]];
    }
    function details() {
        const pane = parseInt(tour.option("WIDTH")) >= 1200;
        const open = (account, chat) => [() => { App.openChat(account, chat); }, 700];
        const up = () => count("details-page") === 1;
        const about = (account, chat) => [open(account, chat), [() => { if (!up()) tour.tap("chat-about"); }, 500], check("the page about " + chat, up)];
        const leave = pane ? [] : [tap(narrow ? "chat-back" : "dialog-close"), check("it is gone", () => !up())];
        const media = () => count("media-tab") === 4;
        const without = (...names) => names.every(name => count(name) === 0);
        const members = many => T.count("1 member", "{} members", many);
        const choose = name => [[() => { const field = tour.find("person-field"); field.forceActiveFocus(); field.selectAll(); }, 100], type(name), until(() => count("person") === 1), key(Qt.Key_Return)];
        const all = key(Qt.Key_A, Qt.ControlModifier), carmen = "Carmen Ortiz";
        let before = 0;
        return [
            until(() => count("chat-row") >= 8), wait(300),
            open("matrix-1", "room"), tap("chat-about"), check("nothing where the network does not tell", () => !up() && !ChatInfo.offered),

            // Somebody, and what is set for them.
            open("whatsapp-1", "marta"), [() => { before = asked("chat_details"); }, 10], tap("chat-about"), check("it asks who is there", () => up() && asked("chat_details") === before + 1), shot("01-person"),
            check("what is known of her", () => shownIn("details-address") === "+34 600 123 456" && shownIn("details-about") === "Siempre cuesta arriba" && shownIn("details-presence") === T.of("online")),
            check("nothing of a group", () => without("members-heading", "details-name-change", "details-topic")),
            tap("details-mute"), offers("for how long", ["8 hours", "1 week", "Always"]), shot("01b-mute"), pick("1 week"), until(() => ChatInfo.muted && tour.find("details-mute").title === T.of("Unmute")),
            tap("details-mute"), until(() => !ChatInfo.muted), tap("details-keep"), check("its media stay", () => Chat.keepMedia && lastAsked("set_chat_keep_media").keep === true), shot("01c-kept"), tap("details-keep"),
            tap("details-media"), check("all that was sent", () => media() && up() === pane), shot("01d-media"), key(Qt.Key_Escape), check("back to where it was opened", () => !media() && up() === (pane || narrow)),
            ...about("whatsapp-1", "marta"), tap("details-search"), check("looking for something", () => tour.find("chat-search")?.activeFocus && up() === pane), key(Qt.Key_Escape), check("the messages again", () => tour.find("chat-search") === null),

            // A group the user runs. Its name, and what it is about.
            ...about("whatsapp-1", "garden"), until(() => count("member") > 5), wait(200), shot("02-group"), check("who is in it", () => shownIn("members-heading") === members(24) && without("members-note")),
            tap("details-name-change"), check("its name, to be written", () => tour.find("details-name-field")?.activeFocus && tour.find("details-name-field").text === "Huerto del barrio"), shot("03-renaming"),
            type(" y más"), key(Qt.Key_Escape), check("only that is left", () => up() && without("details-name-field") && shownIn("details-name") === "Huerto del barrio"),
            tap("details-name-change"), all, type("Huerto nuevo"), key(Qt.Key_Return), check("on its way", () => ChatInfo.naming && shownIn("details-name") === "Huerto nuevo" && Chat.name === "Huerto del barrio"), shot("03b-on-its-way"),
            until(() => !ChatInfo.naming && Chat.name === "Huerto nuevo"),
            tap("details-name-change"), all, type("fail"), key(Qt.Key_Return), until(() => saidUnreached("Could not change the chat")), check("the one it had", () => shownIn("details-name") === "Huerto nuevo"), shot("03c-refused"),
            tap("details-topic-change"), shot("04-describing"), all, type("Riego y semillas"), tap("details-topic-accept"), until(() => !ChatInfo.describing), check("what it is about now", () => shownIn("details-topic") === "Riego y semillas" && lastAsked("administer").action.do === "describe"), wait(3000),

            // Its members, looked for, and what is done with them.
            reveal("members-field"), tap("members-field"), type("ra"), check("those who are found", () => count("member") === 2 && without("members-add")), shot("05-members-found"), type("zz"), check("nobody", () => count("members-nothing") === 1), shot("05b-nobody"),
            key(Qt.Key_Escape), check("everybody again", () => up() && tour.find("members-field").text === "" && count("member") > 5),
            check("nothing with oneself, nor with the owner", () => !memberRow(T.of("You")).tappable && !memberRow("Olga Ruiz").tappable && memberRow("Marcos").tappable),
            ...tapMember(carmen), offers("what can be done", ["Message", "Make admin", "Remove from the group"]), shot("06-member"), pick("Make admin"), check("on its way", () => memberRow(carmen).busy), shot("06b-on-its-way"),
            until(() => memberRow(carmen)?.mark === T.of("Admin")), ...tapMember(carmen), offers("and back", ["Message", "Remove as admin", "Remove from the group"]), key(Qt.Key_Escape),
            [() => { before = root.said.length; }, 10], ...tapMember("Bruno"), pick("Make admin"), until(() => root.said.length === before + 1), check("why not", () => root.said[before].startsWith("Bruno: ") && memberRow("Bruno").mark === ""), shot("06c-refused"), wait(3000),
            ...tapMember(carmen), pick("Remove from the group"), check("asked first", () => questionSays() === T.fill("Remove {} from the group?", carmen) + "\n"), shot("07-remove"), tap("ask-accept"), until(() => shownIn("members-heading") === members(23) && nthTitled("member", carmen) < 0), reveal("members-heading"), shot("07b-removed"),

            // Others are brought in. Who can only be invited comes back.
            tap("members-add"), until(() => count("person") > 3), wait(200), shot("08-add"), check("only who is not in it", () => { for (let n = 0, item; (item = tour.find("person", n)); ++n) if (item.name === "Bruno") return false; return true; }),
            ...choose("paula"), ...choose("nadie"), ...choose("vera"), check("three of them", () => count("person-chip") === 3), shot("08b-chosen"),
            [() => { before = root.said.length; }, 10], tap("members-bring"), until(() => count("invited") === 1), wait(200), shot("09-only-invited"), check("and who cannot be", () => root.said.length === before + 1 && root.said[before].startsWith("Nadie: ")),
            tap("invite"), until(() => count("invite-sent") === 1), check("the invitation", () => lastAsked("administer").action.do === "invite"), shot("09b-invited"), key(Qt.Key_Escape), check("one more", () => up() && without("invited") && shownIn("members-heading") === members(24)),

            // The links that were sent.
            reveal("details-media"), tap("details-media"), tap("media-tab", 3), until(() => count("shared-row") === 4), wait(200), check("every link, and nothing else", () => count("shared-link") === 5), shot("10-links"), tap("shared-link", 0), key(Qt.Key_Escape),

            // What is lost at the end of the page. A group that is left is
            // still there, and nothing is written in it.
            ...about("whatsapp-1", "garden"), reveal("details-danger"), shot("11-end"),
            [() => { tour.tap("details-danger", nthTitled("details-danger", T.of("Leave"))); }, 500], shot("11b-leave"), tap("ask-accept"), until(() => count("chat-left") === 1), wait(300), shot("12-left"),
            check("nothing to write with, and no page", () => !up() && without("entry")), ...leaveChat(), ...menuOfChat("garden"), check("it can be deleted", () => entries().includes(T.of("Delete chat")) && !entries().includes(T.of("Leave"))), shot("12b-menu-of-its-row"), key(Qt.Key_Escape),
            ...about("whatsapp-1", "garden"), until(() => count("member") > 5), check("nothing to change in it", () => without("details-name-change", "details-topic-change", "members-add")), shot("12c-about-it"), ...leave,

            // One where the user is one more, and a channel.
            ...about("whatsapp-1", "stairs"), until(() => count("member") === 5), wait(200), shot("13-as-a-member"), check("nothing to change", () => without("details-name-change", "details-topic-change", "members-add", "members-field")),
            ...tapMember("Teo"), offers("one can write to them", ["Message"]), pick("Message"), until(() => Chat.name === "Teo" && Chat.open), wait(300), check("the conversation with them", () => up() === pane), shot("13b-with-one-of-them"),
            ...about("telegram-1", "news"), until(() => count("member") === 3), reveal("members-note"), check("not all of them are listed", () => shownIn("members-heading") === members(1250) && shownIn("members-note") === T.fill2("Showing {} of {} members", "3", "1250")), shot("14-channel"), ...leave,

            // The window gets wider and narrower while it is open.
            ...about("whatsapp-1", "stairs"), until(() => count("member") === 5), ...(pane ? [] : [[() => { tour.resize(1300, 720); }, 600], check("beside the conversation", () => up() && count("aside-close") === 1)]),
            ...chatMenu(), offers("the menu has it", usual), key(Qt.Key_Escape), open("whatsapp-1", "marta"), check("it is about her now", () => up() && shownIn("details-name") === "Marta Gil"), shot("15-beside"),
            [() => { tour.resize(1000, 720); }, 600], check("nothing covers the conversation by itself", () => !up()), [() => { tour.resize(1300, 720); }, 600], check("there is room for it again", up),
            tap("aside-close"), check("closed", () => !up()), open("whatsapp-1", "stairs"), check("for the next ones, too", () => !up()),
            [() => { tour.resize(1000, 720); }, 600], tap("chat-about"), check("over the conversation", () => up() && count("dialog-close") === 1), [() => { tour.resize(400, 720); }, 600], check("in its place", () => up() && count("chat-back") === 1 && without("dialog-back")), shot("15b-narrow"),
            tap("details-media"), check("over it", () => media() && !up()), [() => { tour.resize(1000, 720); }, 600], check("what covers it stays", () => media() && !up()), key(Qt.Key_Escape), check("back to the messages", () => !media() && !up()),

            // Left on another device while something is written in it. The
            // keyboard has nowhere to write then, here nor in one that is
            // opened with the keyboard still in the entry of another chat.
            tap("entry"), type("Mañana"), check("something is written", () => tour.find("entry").activeFocus && Chat.draft === "Mañana"),
            [() => { before = asked("send_text"); ChatActs.run("whatsapp-1", "stairs", "leave"); }, 300], until(() => count("chat-left") === 1), wait(300),
            type(" no"), key(Qt.Key_Return), wait(300), check("nothing is written nor sent there", () => without("entry") && Chat.draft === "Mañana" && asked("send_text") === before), shot("16-left-while-writing"),
            open("whatsapp-1", "marta"), tap("entry"), check("the entry of another one", () => tour.find("entry").activeFocus && tour.find("entry").text === ""), open("whatsapp-1", "stairs"),
            type("otra vez"), key(Qt.Key_Return), wait(300), check("nor when it is opened", () => count("chat-left") === 1 && Chat.draft === "Mañana" && asked("send_text") === before),
            open("whatsapp-1", "marta"), check("the other one has the keyboard again", () => tour.find("entry")?.activeFocus && tour.find("entry").text === ""),
        ];
    }

    // The rows of the list, their menu, the archive, the search over all of it
    // and the conversations that begin there.
    function list() {
        const talk = word => [[() => { App.openChat("matrix-1", "room"); }, 700], [() => { Chat.sendText(word); }, 500], ...leaveChat()];
        const high = height => () => chatRows().length > 5 && chatRows().every(row => row.height === height) && tour.find("archive-row").height === height;
        const top = () => [() => { tour.find("chats").positionViewAtBeginning(); }, 200];
        const people = () => { const out = []; for (let n = 0, item; (item = tour.find("person", n)); ++n) out.push(item.name); return out; };
        const says = (...texts) => check("it asks: " + texts[0], () => texts.every(text => questionSays().includes(text)));
        const look = text => [[() => { const field = tour.find("search-field"); field.clear(); field.forceActiveFocus(); }, 100], type(text), wait(400), until(() => !Everywhere.looking)];
        const begin = [tap(narrow ? "round-new" : "new-chat"), until(() => count("person") > 4)];
        return [
            until(() => count("chat-row") >= 6), wait(300), check("even rows, of their height", high(narrow ? 72 : 64)), check("nothing looks chosen", () => chatRows().every(row => !row.current)),
            check("pinned, muted and marked", () => having("chat-pinned") === 1 && chatNamed("office").pinned && chatNamed("general").muted && (narrow || has(chatNamed("studio"), "chat-dot"))), shot("r0-list"),
            [() => { const view = tour.find("chats"); view.contentY = view.originY + view.contentHeight + view.bottomMargin - view.height; }, 300], check("how far each got", () => ["pending", "failed", "sent", "delivered"].every(status => chatRows().some(row => row.status === status))), shot("r0a-the-rest"), top(),
            ...talk("others"), until(() => chatNamed("team").typing), wait(200), shot("r1-typing"), until(() => !chatNamed("team").typing),
            act("appearance"), reveal("compact"), tap("compact"), shot("r2-appearance"), closeAll(), check("lower", high(56)), check("both interfaces read it", () => JSON.parse(tour.read(tour.option("LOOK"))).compact === true), shot("r2a-compact"),
            [() => { Theme.set("scheme", Theme.dark ? "light" : "dark"); }, 300], shot("r2b-compact-other-scheme"), [() => { Theme.set("compact", false); }, 300], shot("r2c-other-scheme"), [() => { Theme.set("scheme", Theme.dark ? "light" : "dark"); }, 300],

            // The menu of a group.
            ...menuOfChat("team"), offers("a group of one's own", ["Mark as read", "Pin", "Mute", "Archive", "Clear chat", "Leave", "Delete and leave", "Delete group for everyone"]), shot("r3-group"),
            check("the chat did not open", () => !Chat.open || Chat.chat === "room"), pick("Mute"), offers("for how long", ["8 hours", "1 week", "Always"]), shot("r3a-mute"), pick("8 hours"), until(() => chatNamed("team").muted),
            check("until then", () => Math.abs(lastAsked("set_chat_muted").until - Date.now() - 28800000) < 60000), shot("r3b-muted"),
            ...menuOfChat("team"), pick("Unmute"), until(() => !chatNamed("team").muted), ...menuOfChat("team"), pick("Pin"), until(() => chatNamed("team").pinned), wait(300), check("on top", () => listed().slice(0, 2).includes("team")),
            ...menuOfChat("team"), pick("Unpin"), until(() => !chatNamed("team").pinned), ...menuOfChat("team"), pick("Mark as read"), until(() => chatNamed("team").unread === 0),
            ...menuOfChat("team"), pick("Mark as unread"), until(() => chatNamed("team").flagged), wait(200), check("a dot", () => has(chatNamed("team"), "chat-dot") && !has(chatNamed("team"), "chat-count")), shot("r3c-marked"),
            pickChat("team"), ...leaveChat(), until(() => !chatNamed("team").flagged),
            ...menuOfChat("team"), pick("Delete group for everyone"), says(T.fill("Delete {} for everyone?", "Equipo de senderismo"), T.of("You will leave the group.")), shot("r3d-for-everyone"), key(Qt.Key_Return), check("the key says no", () => questionSays() === "" && asked("delete_chat") === 0),

            // Of one with somebody.
            ...menuOfChat("marta"), offers("a direct one", ["Mark as unread", "Pin", "Mute", "Archive", "Clear chat", "Block", "Delete chat"]), shot("r4-direct"),
            pick("Block"), says(T.fill("Block {}?", "Marta Gil")), shot("r4a-block"), tap("ask-cancel"), check("not without a yes", () => asked("set_blocked") === 0),
            ...menuOfChat("marta"), pick("Block"), tap("ask-accept"), until(() => asked("set_blocked") === 1), wait(300), ...menuOfChat("marta"), pick("Unblock"), check("that is not asked", () => questionSays() === ""), until(() => asked("set_blocked") === 2),
            ...menuOfChat("marta"), pick("Clear chat"), says(T.of("Clear this chat?")), shot("r4b-clear"), tap("ask-tick"), tap("ask-accept"), until(() => chatNamed("marta").preview === ""), check("for her too", () => lastAsked("clear_chat").for_everyone === true),
            ...menuOfChat("marta"), pick("Delete chat"), says(T.of("Delete this chat?")), shot("r4c-delete"), tap("ask-tick"), says(T.fill("It is deleted for {} too.", "Marta Gil")), shot("r4d-delete-for-both"), tap("ask-accept"), until(() => !listed().includes("marta")),
            check("so it was asked", () => lastAsked("delete_chat").for_everyone === true),
            ...menuOfChat("noor"), offers("a network that keeps it all", ["Mark as read", "Pin", "Mute", "Archive", "Clear on this device", "Delete chat"]), pick("Clear on this device"), says(T.of("Clear this chat?")), shot("r5-clear-here"), tap("ask-cancel"),
            ...menuOfChat("loft"), offers("one that was left", ["Mark as unread", "Pin", "Mute", "Archive", "Clear chat", "Delete chat"]), shot("r6-left"), key(Qt.Key_Escape),
            [() => { root.said = []; }, 10], ...menuOfChat("general"), pick("Pin"), until(() => root.said.length > 0), check("it says why, and nothing changes", () => saidUnreached("Could not change the chat") && !chatNamed("general").pinned), shot("r6a-refused"),
            ...menuOfChat("readers"), pick("Leave"), says(T.fill("Leave {}?", "Club de lectura"), T.of("You will leave the group.")), shot("r7-leave"), tap("ask-accept"), until(() => asked("leave_chat") === 1), wait(400),
            ...menuOfChat("readers"), offers("it can be deleted now", ["Mark as read", "Pin", "Mute", "Archive", "Clear chat", "Delete chat"]), key(Qt.Key_Escape),
            ...menuOfChat("office"), pick("Delete and leave"), says(T.fill("Delete and leave {}?", "Oficina"), T.of("You will leave the group.")), shot("r7a-delete-and-leave"), tap("ask-accept"), until(() => !listed().includes("office")), wait(400),
            // A conversation on screen that is emptied is still there.
            [() => { App.openChat("whatsapp-1", "voices"); }, 700], check("full", () => count("bubble") > 1), ...leaveChat(), ...menuOfChat("voices"), pick("Clear chat"), tap("ask-accept"), wait(1000), check("empty, and open", () => Chat.open && Chat.chat === "voices" && every.count === 0),

            // The archive.
            top(), ...menuOfChat("carla"), pick("Archive"), until(() => Chats.archived === 2), wait(300), top(), check("out of the list", () => !listed().includes("carla")), tap("archive-row"),
            check("a page of its own", () => seen("carla", "flat") && count("network-tab") + count("archive-row") + count("round-new") === 0 && tour.find("list-title").text === T.of("Archived")), shot("r8-archive"),
            ...menuOfChat("carla"), offers("the way back", ["Mark as unread", "Pin", "Mute", "Unarchive", "Clear chat", "Block", "Delete chat"]), shot("r8a-unarchive"), pick("Unarchive"), until(() => seen("flat")),
            pickChat("flat"), check("it opens", () => Chat.chat === "flat"), ...leaveChat(), check("and the page is still there", () => Chats.archive), key(Qt.Key_Escape), check("a key leaves it", () => !Chats.archive && count("archive-row") === 1),
            tap("archive-row"), tap("archive-back"), check("and the arrow", () => !Chats.archive),

            // Pulled down, or with the keys, wherever the keyboard is.
            [() => { tour.find("chats").forceActiveFocus(); }, 100], ...(narrow ? [[() => { tour.drag("chats", 0, 160, 300); }, 700]] : [type("m")]),
            check("a field to write in", () => tour.find("search-field")?.activeFocus && tour.find("search-field").text === (narrow ? "" : "m")), ...look("manana"), check("without the accents, and in what was said last", () => seen("news")), shot("r9-said-last"),
            ...look("gracias"), check("chats and messages", () => count("chats-heading") === 1 && seen("studio") && Everywhere.count > 9), shot("r9a-both"),
            [() => { tour.find("chats").contentY += 420; }, 400], shot("r9b-messages"), check("those of the archive say so", () => { for (let n = 0, item; (item = tour.find("found-message", n)); ++n) if (item.chat === "flat") return item.tagged; return false; }),
            ...look("piso"), check("an archived chat", () => seen("flat") && has(chatNamed("flat"), "chat-tag") && count("messages-heading") === 0), shot("r9c-archived"),
            ...look("zzz"), check("nothing", () => count("not-found") === 1 && count("chats-heading") === 0), shot("r9d-nothing"),
            ...look("bien"), check("only messages", () => count("chats-heading") === 0 && count("messages-heading") === 1), tap("found-message", 1), until(() => tour.find("messages").sought === "b"), shot("r9e-found"), ...leaveChat(),
            check("the search is still there", () => tour.find("search-field").text === "bien"), key(Qt.Key_Escape), check("until it is left", () => !Chats.searching && count("search-field") === 0 && count("network-tab") > 0),

            // A conversation.
            ...begin, check("large enough", () => fingers("person") && fingers("new-group") && fingers("new-account")), shot("n0-new"), check("those of the account", () => people()[0] === "Alba Ferrer"),
            check("the keyboard waits on a phone", () => tour.find("person-field").activeFocus === !narrow),
            tap("new-account"), shot("n1-accounts"), pick("Telegram · +34 600 000 001"), until(() => people().join() === "Pablo"), check("no groups there", () => count("new-group") === 0), shot("n1a-telegram"),
            tap("new-account"), pick("WhatsApp · +34 600 000 001"), until(() => count("new-group") === 1 && count("person") > 4),
            [() => { tour.find("person-field").forceActiveFocus(); }, 50], type("inigo"), until(() => people().join() === "Íñigo Sáenz"), wait(500), shot("n2-found"),
            [() => { tour.find("person-field").text = ""; }, 100], type("nobody at all"), until(() => count("nobody") === 1), check("nobody", () => tour.find("nobody").text === T.of("No results")), shot("n2a-nobody"),
            // Why the service cannot say who there is, and a number however it is written.
            [() => { tour.find("person-field").text = ""; root.said = []; }, 100], type("fail"), until(() => count("nobody") === 1 && tour.find("nobody").text === unreached("Could not load the list")), check("no note for it", () => root.said.length === 0), shot("n2c-trouble"),
            [() => { tour.find("person-field").text = ""; }, 100], type("(611) 000-014"), until(() => people().join() === "Íñigo Sáenz"), shot("n2d-number"),
            [() => { tour.find("person-field").text = ""; root.said = []; }, 100], type("nadie"), until(() => people().join() === "Nadie"), key(Qt.Key_Return), until(() => root.said.length > 0), check("it says why", () => saidUnreached("Could not open the chat") && count("people") === 1), shot("n2b-refused"),
            [() => { tour.find("person-field").text = ""; }, 100], type("+34 699 111 222"), until(() => people().join() === "+34 699 111 222"), shot("n3-address"),
            // Return behind the last figure waits for whom the service finds.
            [() => { tour.find("person-field").text = ""; }, 100], [() => { tour.find("person-field").text = "+34 699 111 222"; tour.key(Qt.Key_Return, 0); }, 10], check("not yet", () => Chat.name !== "+34 699 111 222"), until(() => Chat.name === "+34 699 111 222"), wait(300), check("it is open", () => count("people") === 0 && App.chatShown), shot("n3a-begun"),
            // The keyboard was in a conversation: Escape is still for the list.
            tap("entry"), ...leaveChat(), tap("archive-row"), check("the archive", () => count("archive-back") === 1), key(Qt.Key_Escape), check("the whole list", () => count("archive-back") === 0),

            // And a group.
            ...begin, tap("new-group"), until(() => count("person") > 4), wait(200), check("not yet", () => !tour.find("group-create").enabled && tour.find("group-note").text === T.of("Add at least one person")), shot("n4-group"),
            tap("person", 0), tap("person", 2), [() => { tour.find("person-field").forceActiveFocus(); }, 50], type("joaquin"), until(() => count("person") === 1), wait(300), tap("person"), check("three of them", () => count("person-chip") === 3 && !tour.find("group-create").enabled),
            check("large enough", () => fingers("person") && (!narrow || fingers("person-chip")) && fingers("group-name") && fingers("group-create")), tap("group-name"), type("fail"), check("now it can", () => tour.find("group-create").enabled), shot("n4a-filled"),
            tap("group-create"), until(() => tour.find("group-note")?.text === unreached("Could not create the group")), check("nothing is lost", () => count("person-chip") === 3 && tour.find("group-name").text === "fail"), shot("n4b-failed"),
            key(Qt.Key_Escape), check("the first page", () => count("group-name") === 0 && count("new-group") === 1), tap("new-group"), until(() => count("person-chip") === 3), tap("person-chip"), check("one less", () => count("person-chip") === 2),
            [() => { const field = tour.find("group-name"); field.forceActiveFocus(); field.selectAll(); }, 50], type("Sierra"), key(Qt.Key_Return), until(() => Chat.name === "Sierra"), wait(400), check("it is open", () => count("group-name") === 0 && App.chatShown), shot("n5-made"),
            check("with those", () => lastAsked("create_group").members.length === 2 && lastAsked("create_group").name === "Sierra"), ...leaveChat(), wait(300), check("on top of the list", () => listed()[0] === Chat.chat), shot("n5a-in-the-list"),
            // The next one starts empty, and so does one with another account. Going back keeps what is looked for.
            ...begin, tap("new-group"), until(() => count("person") > 4), wait(200), check("nothing is left of the last one", () => tour.find("person-field").text === "" && NewChat.members.query === "" && count("person-chip") === 0), shot("n6-another"),
            [() => { tour.find("person-field").forceActiveFocus(); }, 50], type("bruno"), until(() => people().join() === "Bruno"), key(Qt.Key_Escape), check("another page, another search", () => tour.find("person-field").text === ""),
            tap("new-group"), check("still there", () => tour.find("person-field").text === "bruno"), until(() => people().join() === "Bruno"), key(Qt.Key_Escape),
            tap("new-account"), pick("WhatsApp · +52 55 1234 5678"), until(() => count("new-group") === 1 && count("person") > 4), tap("new-group"), until(() => count("person") > 4), wait(200),
            check("nor with this one", () => tour.find("person-field").text === "" && NewChat.members.query === ""), shot("n6a-another-account"), closeDialogIfAny(), closeAll(),
            // Asked for again while it still goes away.
            ...begin, [() => { tour.find("person-field").forceActiveFocus(); }, 50], type("bruno"), until(() => people().join() === "Bruno"), [() => { tour.key(Qt.Key_Escape, 0); }, 30], act("new-chat"),
            check("empty, and with everybody", () => tour.find("person-field").text === "" && NewChat.people.query === "" && count("person") > 4), closeAll(),
            ...(narrow ? [] : [key(Qt.Key_N, Qt.ControlModifier), until(() => count("person") > 4), closeDialog()]),
        ];
    }

    // Many networks, then one.
    function tabs() {
        const every = ["", "whatsapp", "telegram", "matrix", "discord", "instagram", "signal", "carrier-pigeon"];
        const say = text => [() => { Chat.sendText(text); }, 600];
        const connections = () => tour.find("connections")?.text ?? "";
        const badges = () => having("network-badge"), all = () => chatRows().length;
        let before = 0;
        return [
            until(() => count("chat-row") >= 9), wait(300), shot("f0-all"),
            check("a tab for each", () => Chats.tabs.map(tab => tab.id).join() === every.join() && Chats.tab === ""),
            check("what there is to read", () => Chats.counts[""] === 6 && Chats.counts["whatsapp"] === 3 && Chats.counts["telegram"] === 1 && Chats.counts["discord"] === 0 && Chats.counts["instagram"] === 1),
            check("under the thumb, or on top", () => { const y = tour.find("network-tab").mapToItem(null, 0, 0).y; return y === (narrow ? parseInt(tour.option("HEIGHT")) - 44 : 56); }),
            check("large enough for a finger", () => fingers("network-tab") && fingers("only-unread") && fingers("only-groups")),
            check("the badges", () => badges() === all() && having("chat-via") === 0 && count("account-tab") === 0),
            check("nothing is wrong", () => connections() === ""),

            // One network with four accounts.
            pickTab("whatsapp"), check("its chats", () => seen("office", "team", "readers", "marta", "carla", "bridge", "files", "wide", "voices", "unsent")), shot("f1-whatsapp"),
            check("its accounts", () => Chats.sharing.map(one => one.id).join() === ",whatsapp-1,matrix-1,beeper-1,whatsapp-2" && fingers("account-tab")),
            check("which account each comes through", () => having("chat-via") === 3 && badges() === all()),
            pickAccount("whatsapp-1"), check("one of them", () => seen("team", "marta", "files", "wide", "voices", "unsent")), shot("f1b-one-account"),
            // The line goes with a finger, and with the wheel of a mouse.
            [() => { tour.drag("account-line", -160, 0, 300); }, 900], pickAccount("beeper-1"), check("another", () => seen("readers", "carla") && inSight("account-tab", "beeper-1")), shot("f1c-beeper"),
            [() => { before = tour.find("network-tab").mapToItem(null, 0, 0).x; tour.wheel("network-line", false); }, 300], shot("f1d-wheel"),
            check("the wheel goes sideways", () => tour.find("network-line").still === (tour.find("network-tab").mapToItem(null, 0, 0).x === before)), [() => { tour.wheel("network-line", true); }, 300],

            // Through all of them with the keys.
            ...every.slice(2).map((id, n) => [key(Qt.Key_Tab, Qt.ControlModifier), check("the next one", () => Chats.tab === id && Chats.account === "" && inSight("network-tab", id)), wait(100), shot("f2-" + (n + 1) + "-" + id)]).reduce((all, some) => all.concat(some), []),
            check("no badge where all are alike", () => badges() === 0 && having("network-edge") === 0),
            key(Qt.Key_Tab, Qt.ControlModifier), check("after the last, the first", () => Chats.tab === ""),
            key(Qt.Key_Backtab, Qt.ControlModifier | Qt.ShiftModifier), check("and back", () => Chats.tab === "carrier-pigeon" && seen("loft")),
            key(Qt.Key_3, Qt.ControlModifier), check("by its number", () => Chats.tab === "telegram" && seen("news", "pablo")),
            key(Qt.Key_9, Qt.ControlModifier), check("there is no ninth", () => Chats.tab === "telegram"),
            check("it is remembered", () => Settings.value("interface.tab") === "telegram"),

            // The toggles go along with the tab.
            key(Qt.Key_1, Qt.ControlModifier), [() => { Chats.unreadOnly = true; }, 300], check("unread ones, muted ones too", () => seen("office", "team", "noor", "readers", "general", "studio", "news", "pablo")), shot("f3-unread"),
            check("it can be seen that they are", () => atHand("only-unread")), [() => { tour.wheel("network-line", false); }, 300], check("also from further on", () => atHand("only-unread")), [() => { tour.wheel("network-line", true); }, 300],
            [() => { Chats.groupsOnly = true; }, 300], check("and groups", () => seen("office", "team", "readers", "general") && atHand("only-unread") && atHand("only-groups")), shot("f3b-unread-groups"),
            key(Qt.Key_7, Qt.ControlModifier), check("with the tab beside them", () => inSight("network-tab", "signal")), shot("f3d-far-tab"), tap("only-groups"), check("where it is touched", () => !Chats.groupsOnly && Chats.unreadOnly && atHand("only-unread")), [() => { Chats.groupsOnly = true; }, 300],
            key(Qt.Key_4, Qt.ControlModifier), check("none of them", () => Chats.state === "nothing" && count("chats") === 0), shot("f3c-nothing"),
            tap("instead-action"), check("all of the tab", () => Chats.tab === "matrix" && !Chats.unreadOnly && !Chats.groupsOnly && seen("room")),

            // What is looked for is in all of them.
            tap("search"), type("ar"), check("in every network", () => listed().includes("marta") && listed().includes("carla") && listed().includes("news") && badges() === all() && count("network-tab") === 0), shot("f4-search"),
            key(Qt.Key_9, Qt.ControlModifier), check("a tab that is not there leaves it alone", () => Chats.query === "ar" && Chats.tab === "matrix" && tour.find("search").checked),
            key(Qt.Key_2, Qt.ControlModifier), check("a key is back in the tabs", () => Chats.query === "" && Chats.tab === "whatsapp" && !tour.find("search").checked && count("network-tab") > 0),

            // A chat that is opened from outside its tab, and one from the list.
            key(Qt.Key_7, Qt.ControlModifier), check("signal", () => seen("noor")),
            pickChat("noor"), check("the tab stays", () => Chat.chat === "noor" && Chats.tab === "signal"), ...leaveChat(),
            [() => { App.openChat("telegram-1", "pablo"); }, 700], check("the list goes where it is", () => Chat.chat === "pablo" && Chats.tab === ""), shot("f5-from-outside"),
            check("which is not remembered", () => Settings.value("interface.tab") === "signal"),

            // Read, it stays until another one is opened.
            ...leaveChat(), [() => { Chats.unreadOnly = true; }, 300], pickChat("readers"), ...leaveChat(),
            check("it did not go from under the finger", () => listed().includes("readers") && !listed().includes("noor") && Chats.counts["whatsapp"] === 2), shot("f6-read"), [() => { Chats.showAll(); }, 300],

            // What the header says.
            [() => { App.openChat("matrix-1", "room"); }, 700], say("bridges down"), ...leaveChat(), check("two bridges", () => connections() === "WhatsApp, Discord (Beeper): " + T.of("offline")), shot("f7-bridges-down"),
            [() => { App.openChat("matrix-1", "room"); }, 700], say("offline"), ...leaveChat(), check("and an account", () => connections().startsWith("Matrix · ")), shot("f7b-and-an-account"),
            // A mouse over them gets every name.
            tap("connections"), wait(700), shot("f7c-every-name"),
            [() => { App.openChat("matrix-1", "room"); }, 700], say("online"), say("bridges up"), ...leaveChat(), check("all is well", () => connections() === ""),

            // The other mark, in the settings of the appearance.
            act("appearance"), reveal("network-mark"), shot("f8-appearance"), tap("network-mark", 1), closeAll(), check("at the side", () => badges() === 0 && having("network-edge") === all() && tour.read(tour.option("LOOK")).includes('"edge"')), shot("f8b-edge"),
            [() => { Theme.set("scheme", Theme.dark ? "light" : "dark"); }, 300], shot("f8c-edge-other-scheme"),
            act("appearance"), reveal("network-mark"), tap("network-mark", 0), closeAll(), check("and back", () => badges() === all()), shot("f8d-badge-other-scheme"),
            [() => { Theme.set("scheme", Theme.dark ? "light" : "dark"); Theme.set("text_percent", 200); }, 400], pickTab("whatsapp"), shot("f9-large-text"), check("in its place", () => tour.overflow("chats") === "" && tour.overflow("chat-row") === ""),
            check("still large enough", () => fingers("network-tab") && fingers("account-tab")), [() => { Theme.set("text_percent", 100); }, 300],

            // With one network there is nothing to separate.
            [() => { App.openChat("whatsapp-1", "unsent"); }, 700], say("one network"), ...leaveChat(), until(() => Chats.tabs.length === 0),
            check("as it always was", () => count("network-tab") + count("only-unread") + count("account-tab") + badges() + having("chat-via") === 0 && Chats.tab === "" && seen("team", "marta", "files", "wide", "voices", "unsent")), check("and in its place", () => tour.find("chats").y === 58), shot("g0-one-network"),
            key(Qt.Key_2, Qt.ControlModifier), check("nor for the keys", () => Chats.tab === ""),
            [() => { App.openChat("whatsapp-1", "unsent"); }, 700], say("many chats"), ...leaveChat(), until(() => count("only-unread") === 1), check("only the toggles", () => count("network-tab") === 0 && count("only-groups") === 1), shot("g1-many-chats"),
            tap("only-groups"), check("groups", () => seen("team", "wide")), shot("g2-groups"),
        ];
    }

    // Nobody answers at first.
    function absent() {
        const loading = () => count("placeholders") === 1 && count("instead") + count("notice") + count("network-tab") === 0;
        return [
            check("not yet known", () => Chats.state === "loading" && loading()), shot("h0-loading"),
            until(() => Chats.state === "away"), check("it says so, once", () => count("instead") === 1 && count("notice") + count("placeholders") === 0), shot("h1-not-running"),
            tap("instead-action"), check("it is looked for again", loading), until(() => Chats.state === "away"),
            [() => { tour.write(tour.option("WANTED"), ""); }, 500], tap("instead-action"), check("again", loading),
            until(() => !Accounts.unreachable), check("it is there, and has said nothing", () => loading()), shot("h2-loading"),
            until(() => Chats.state !== "loading"), check("as it was left", () => Chats.state === "list" && Chats.tab === "signal" && seen("noor") && count("placeholders") === 0), check("with its tab in sight", () => inSight("network-tab", "signal")), shot("h3-list"),
        ];
    }

    // With a daemon that only fetches what it is asked for.
    function older() {
        return [
            until(() => count("chat-row") >= 8), check("it says so", () => Accounts.notice === T.of("The background service is from another version of Confluence. Restart it or the device.")), shot("d0-list"),
            act("new-chat"), check("no conversation can begin", () => !NewChat.able && count("new-chat") + count("round-new") + count("person-field") === 0),
            [() => { App.openChat("whatsapp-1", "files"); }, 800], until(() => tour.find("messages").count === 28), ...pages("d1-states-", 3),
            check("nothing was asked for", () => asked("fetch_media") === 0),
            ...tapMessage("media-tile", "image-remote"), check("a tap asks", () => viewOf("image-remote") === "waiting" || viewOf("image-remote") === "here"), shot("d2-coming"),
            until(() => viewOf("image-remote") === "here"), ...tapMessage("sticker-spot", "sticker-waiting"), until(() => viewOf("sticker-waiting") === "here"), wait(200), shot("d3-sticker"),
            ...tapMessage("media-tile", "image-remote"), check("the viewer works", () => viewing("image-remote")), wait(300), shot("d4-viewer"), key(Qt.Key_Escape),
            // Only what needs nothing of it.
            ...menuOf("image-here"), offers("little can be done", ["Reply", "Copy", "Save a copy…", "Open with another application", "Save to stickers", "Details"]), shot("d5-menu"), key(Qt.Key_Escape),
            tap("chat-menu"), offers("and with the conversation", ["Appearance"]), key(Qt.Key_Escape),
            [() => { Outgoing.offer(Outgoing.here(), [App.fileUrl(tour.option("PHOTO"))], false); }, 700], tap("send-files-go"), wait(900), check("a file has one row", () => tour.find("messages").count === 29 && newest().status === "read"), shot("d6-sent"),
            check("it only got what it knows", () => asked("fetch_media") === 2 && asked("list_transfers") + asked("cancel_transfer") + asked("get_settings") + asked("network_hint") + asked("quit") === 0),

            // Its settings are of this program only, until it is another one.
            ...leaveChat(), act("settings"), wait(300), shot("d7-settings"), ...turnTo("storage"), check("it says why", () => count("settings-older") === 1), shot("d8-older-service"),
            ...turnTo("accounts"), check("everywhere", () => count("settings-older") === 1), ...turnTo("appearance"), check("but here", () => count("settings-older") === 0 && count("scheme") === 3), ...turnTo("general"),
            until(() => Preferences.replaceable), tap("settings-restart"), until(() => count("settings-away") === 1), check("it was asked to leave", () => asked("quit") === 1 && asked("storage_usage") + asked("get_settings") + asked("set_settings") === 0), wait(300), shot("d9-gone"), closeAll(),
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
            // It starts with every row on show, whatever the accounts are.
            act("settings"), until(() => Preferences.about.accounts.summary !== ""), shot("e1-no-accounts"), ...turnTo("privacy"), shot("e2-every-row"), check("also that of a network", () => count("privacy.online") === 1), closeAll(),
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
            tap("send"), wait(900), check("it records", () => Recorder.active && Recorder.look !== "kept"),
            pablo, check("not in another chat", () => !Recorder.active && Recorder.look !== "kept" && entry().text === "Otra cosa"), shot("91-other-chat"),
            [() => { entry().clear(); }, 100],
            marta, check("it waits in its own", () => Recorder.look === "kept" && !Recorder.active), shot("92-recording-kept"),
            tap("send"), until(() => last().kind === "voice"), wait(400), check("and is sent from there", () => Recorder.look !== "kept"), shot("93-recording-sent"),

            // A call that rings ends it, too.
            tap("send"), wait(400), [() => { Chat.sendText("call"); }, 50], until(() => Calls.phase === "ringing"), wait(300),
            check("nothing records in a call", () => Recorder.look === "kept" && !Recorder.active), shot("94-ringing"),
            tap("call-decline"), until(() => !Calls.active), wait(300), shot("95-after-the-call"),
            // What was said about the call is over the last message for a while.
            tap("record-discard"), check("thrown away", () => Recorder.look !== "kept"), wait(3000),

            // Files that are not there any more are offered again; the daemon
            // brings a picture by itself.
            pablo, until(() => last().message === "paper"), check("the document can be downloaded again", () => last().fileState === "remote"), until(() => viewOf("photo") === "here"), shot("96-files-gone"),
            check("nothing was asked for", () => asked("fetch_media") === 0), tap("file-button"), until(() => last().fileState === "here"), wait(300), shot("97-files-back"),

            // Its sticker is deleted elsewhere while it is seen large.
            tap("stickers"), until(() => tour.find("sticker-cell")), wait(300), ...holdSticker(),
            [() => { Library.applyToAll(["moving"], "remove_sticker"); }, 700], check("it is still there to look at", () => tour.find("preview-send") !== null),
            shot("98-seen-while-deleted"), key(Qt.Key_Escape), wait(200), check("and closes", () => tour.find("preview-send") === null), shot("99-deleted"),
        ];
    }

    // The header of the conversation: what it says, and where that is.
    function headSays(...words) { return Chat.detail === words.join(" · "); }
    function headPlaces() {
        return ["chat-name", "chat-detail", "chat-menu"].map(name => {
            const item = tour.find(name), at = item.mapToItem(null, 0, 0);
            return [at.x, at.y, item.height].join();
        }).join(";");
    }
    // How far under the top of the messages the new ones begin.
    function newsAt() { return tour.find("news-strip")?.mapToItem(tour.find("messages"), 0, 0).y ?? -1; }
    // They begin a little under the top, or all that follows is in sight.
    function newsSeen() {
        const at = newsAt(), view = tour.find("messages");
        return at >= 0 && (Math.abs(view.fromEnd) < 1 ? at < view.height - 20 : at > 40 && at < 120);
    }
    // How many of the other side they are.
    function newsCount() {
        for (let row = 0, n = 0; row < every.count; ++row) {
            n += every.objectAt(row).outgoing ? 0 : 1;
            if (every.objectAt(row).news)
                return n;
        }
        return 0;
    }
    // The menu of the conversation, and one of its entries.
    function chatMenu() { return [tap("chat-menu"), check("large enough for a finger", () => fingers("menu-entry"))]; }
    readonly property var usual: ["Search in this chat", "Media", "Mute", "Keep the media of this conversation", "Details", "Appearance"]
    // The last message of the other side.
    function theirs() {
        for (let row = 0; row < every.count; ++row)
            if (!every.objectAt(row).outgoing)
                return every.objectAt(row).message;
        return "";
    }
    // Pulled with a finger, which is still there after it.
    function pull(message, x, y) { return [() => tour.pull("bubble", x, y ?? 0, nthOf("bubble", idOf(message))), 300]; }
    function lift() { return [() => { tour.lift(); }, 500]; }
    // What the program keeps on the disk of what waits to be sent.
    function drafts() { const text = tour.read(tour.option("DRAFTS")); return text ? JSON.parse(text) : []; }
    function draftOf(id) { return chatNamed(id)?.draft ?? ""; }

    // One conversation from its header to its end, with the demo account. What
    // waits to be sent in it is there again after the interface was killed,
    // which tests/qt_shots.py does between the two rounds.
    function conversation() { return tour.option("ROUND") === "2" ? conversationAgain() : conversationFirst(); }
    function conversationFirst() {
        const open = chat => [() => { App.openChat("demo-1", chat); }, 900];
        const entry = () => tour.find("entry"), view = () => tour.find("messages");
        const answered = "Llevo el";
        let places = "", id = "";
        return [
            wait(900), ...linkDemo(), wait(1200),
            check("no chat is open", () => !Chat.open && (narrow || count("no-chat") === 1)), shot("70-list"),

            // Who is there. Nothing moves when that changes.
            open("ana"), until(() => Chat.detail.startsWith(T.of("online") + " · ")), shot("76-online"),
            open("luis"), until(() => Chat.detail.startsWith(T.of("last seen {}").replace("{}", ""))), shot("76b-last-seen"),
            open("tg-stargazers"), until(() => Chat.detail.startsWith(T.count("1 member", "{} members", 1284) + " · ")), until(() => !Chat.loading), wait(400), check("where the new ones begin, though one came from the network", () => newsCount() === 5 && newsSeen()), shot("76c-members"),
            open("luis"), [() => { places = headPlaces(); }, 10], say("Hola"), until(() => Chat.detailTone === "lively"), check("nothing moved", () => headPlaces() === places), shot("76d-typing"),
            until(() => Chat.detailTone === "plain"), wait(300), check("nor when it was over", () => headPlaces() === places && saying("Hola") !== null && newest().body !== "Hola"),

            // The menu, and how long it is quiet.
            ...chatMenu(), offers("all of it", usual), shot("77-menu"), pick("Mute"), offers("for how long", ["8 hours", "1 week", "Always"]), shot("77b-menu-mute"), pick("1 week"), until(() => ChatActs.ofOpen("demo-1", "luis").includes("unmute")),
            ...chatMenu(), offers("the way back", usual.map(name => name === "Mute" ? "Unmute" : name)), shot("77c-menu-of-a-muted-chat"), pick("Unmute"), wait(300),
            ...chatMenu(), offers("as before", usual), pick("Appearance"), wait(400), shot("77d-appearance"), closeAll(),

            // A message is answered by pulling it. One that is let go too soon,
            // or that goes up, is not.
            [() => { id = theirs(); }, 10], ...goTo(() => id),
            pull(() => id, 40), check("it goes with the finger", () => view().pulled === id && view().by > 0), lift(), check("not far enough", () => Chat.reply.id === undefined && view().by === 0),
            pull(() => id, 10, -60), lift(), check("that was to scroll", () => Chat.reply.id === undefined && view().pulled === ""),
            pull(() => id, 90), wait(200), shot("78-pulled"), lift(), check("answered", () => Chat.reply.id === id), tap("entry"), type(answered), shot("78b-draft"),
            ...(narrow ? leaveChat() : [open("ana")]), check("it waits", () => draftOf("luis") === answered), shot("78c-draft-in-the-list"),
            // So does a recording that is under way when another chat comes.
            open("wa-marta"), tap("send"), wait(1500), check("it records", () => Recorder.active), open("luis"), check("the text and its answer", () => entry().text === answered && Chat.reply.id === id), shot("78d-draft-taken-up"),
            tap("entry"), type(" postre"), wait(1600), check("written down", () => drafts().length === 2 && drafts().some(kept => kept.chat === "luis" && kept.text === "Llevo el postre")),
            // It ends without a word, as when the battery does.
            [() => { tour.write(tour.option("KILL"), id); }, 1000], until(() => false),
        ];
    }
    function conversationAgain() {
        const open = chat => [() => { App.openChat("demo-1", chat); }, 900];
        const entry = () => tour.find("entry"), view = () => tour.find("messages");
        const up = [() => { view().stuck = false; view().contentY = Math.max(view().originY, view().contentY - view().height); }, 300];
        const id = tour.read(tour.option("KILL"));
        let before = 0;
        return [
            until(() => count("chat-row") >= 6), wait(600), check("it still waits", () => draftOf("luis") === "Llevo el postre"), shot("78e-list-after-a-restart"),
            open("luis"), check("the text and what it answers", () => entry().text === "Llevo el postre" && Chat.reply.id === id), shot("78f-draft-after-a-restart"),
            tap("entry"), enter(), until(() => saying("Llevo el postre") !== null), wait(300), check("it answers", () => saying("Llevo el postre").quoteWhat !== ""), until(() => count("writing") === 1), wait(300), shot("78g-sent"),
            open("wa-marta"), check("the recording as well", () => Recorder.look === "kept" && !Recorder.active), shot("78k-recorded-before-the-restart"), tap("send"), until(() => newest().kind === "voice"),
            until(() => drafts().length === 0), wait(1500),

            // What is new begins with a line, once.
            open("wa-neighbours"), until(() => count("news-strip") === 1), check("all of it fits, so it is at the end", () => view().stuck && Math.abs(view().fromEnd) < 1), shot("79-unread"), open("ana"), open("wa-neighbours"), check("read", () => count("news-strip") === 0), shot("79b-read"),

            // Away from the end, and back.
            open("ana"), check("at the end", () => count("to-end") === 0), say("Una más"), up, up, check("the way back", () => count("to-end") === 1), shot("80-away-from-the-end"),
            until(() => view().missed === 1), wait(200), shot("80b-one-came"), check("large enough for a finger", () => fingers("to-end")), tap("to-end"), wait(500), check("there", () => view().stuck && view().missed === 0 && view().fromEnd < 1 && count("to-end") === 0), shot("80c-at-the-end"),

            // The bar takes one there as well.
            [() => tour.hold("messages-bar", 0, -60), 300], check("away with the bar", () => !view().stuck && view().fromEnd >= 80), [() => { tour.release(); }, 400], check("the way back once more", () => count("to-end") === 1), tap("to-end"), wait(500),
            // Taken to a message at the end, one is there: what comes is seen.
            say("Y otra"), [() => { before = every.count; Chat.reach(newest().message); }, 400], check("it is the last one", () => view().fromEnd < 1), until(() => every.count > before), wait(400),
            check("the next one is in sight", () => view().stuck && view().missed === 0 && view().fromEnd < 1), shot("80d-the-next-one"),
            // From a little further up it is as well, or it is said that it came.
            say("Una tercera"), [() => { before = every.count; view().stuck = false; view().contentY -= 30; }, 300], check("the way back from there, too", () => count("to-end") === 1), until(() => every.count > before), wait(300),
            check("and how many came", () => !view().stuck && view().missed === 1 && count("to-end-count") === 1), tap("to-end"), wait(500),

            // One that does not load, and one that was cleared.
            open("broken"), until(() => Chat.says === "failed"), wait(200), shot("81b-failed"), [() => { before = root.said.length; }, 10], tap("chat-failed"), until(() => Chat.says === "failed"), wait(300), check("nothing else says so", () => root.said.length === before), shot("81c-failed-again"),
            open("tg-old-flat"), [() => { ChatActs.run("demo-1", "tg-old-flat", "clear"); }, 900], until(() => Chat.says === "empty"), until(() => count("greeting-sticker") > 0), wait(300), check("nothing begins there", () => count("chat-begins") === 0), shot("81d-nothing"),
            tap("greeting-sticker"), until(() => newest()?.kind === "sticker" || every.count > 1), wait(300), check("that was hello", () => Chat.says === "" && count("chat-empty") === 0), shot("81e-hello"),

            // The search over all the chats, also from the entry of one.
            tap("entry"), key(Qt.Key_K, Qt.ControlModifier), wait(300), check("the list, ready to be written in", () => tour.find("search-field")?.activeFocus && (!narrow || !App.chatShown)), shot("82-search-of-the-list"),
            type("noor"), wait(500), check("it is", () => tour.find("search-field").text === "noor"), key(Qt.Key_Escape),
            // The page about a group that the demo account runs, about one with
            // many more in it than are listed, and what is left of the first.
            open("family"), tap("chat-about"), until(() => count("member") === 4), wait(200), shot("83-group"),
            tap("details-name-change"), key(Qt.Key_A, Qt.ControlModifier), type("La familia"), key(Qt.Key_Return), until(() => Chat.name === "La familia" && !ChatInfo.naming),
            ...tapMember("Carlos"), pick("Make admin"), until(() => memberRow("Carlos")?.mark === T.of("Admin")), ...tapMember("Carlos"), pick("Remove from the group"), tap("ask-accept"), until(() => count("member") === 3),
            reveal("members-add"), tap("members-add"), until(() => count("person") > 3), [() => { tour.find("person-field").forceActiveFocus(); }, 100], type("vera"), until(() => count("person") === 1), key(Qt.Key_Return), tap("members-bring"), until(() => count("invited") === 1), wait(200), shot("83b-only-invited"),
            tap("invite"), until(() => count("invite-sent") === 1), key(Qt.Key_Escape),
            open("tg-stargazers"), tap("chat-about"), until(() => count("member") > 5), check("some of them", () => ChatInfo.note === T.fill2("Showing {} of {} members", "43", "1284")), reveal("members-field"), shot("83c-many"),
            open("family"), [() => { ChatActs.run("demo-1", "family", "leave"); }, 300], until(() => count("chat-left") === 1), wait(300), check("nothing to write with", () => count("entry") === 0), shot("83d-left"),

            // The page of a conversation is still the one that is open.
            ...(narrow ? [] : [open("ana"), tap("entry"), key(Qt.Key_K, Qt.ControlModifier), key(Qt.Key_Escape), [() => { tour.resize(400, 720); }, 500], check("on a narrow window as well", () => App.chatShown && tour.find("entry") !== null), shot("82b-narrow-after-the-search"), [() => { tour.resize(1100, 720); }, 500]]),
        ];
    }

    // The same with networks that are made up, which do as they are told.
    function states() {
        const open = (account, chat) => [() => { App.openChat(account, chat); }, 700];
        const marta = open("whatsapp-1", "marta"), pablo = open("telegram-1", "pablo"), readers = open("beeper-1", "readers");
        const entry = () => tour.find("entry");
        const mine = "+34 600 000 001", kept = "¿A qué hora?";
        const away = () => Accounts.notice === T.of("Background service not reachable");
        const holds = () => entry()?.text === kept && Chat.reply.id === "a";
        let places = "", before = 0;
        return [
            until(() => count("chat-row") >= 6), wait(300), ...(narrow ? [] : [check("nothing is open", () => count("no-chat") === 1), shot("00-right-pane")]),

            // Two accounts of one network, one that others connect to theirs,
            // and one that tells nothing.
            marta, check("she is there", () => headSays(T.of("online"), "WhatsApp", mine)), check("asked once", () => asked("chat_details") === 1), shot("01-two-accounts"),
            open("whatsapp-2", "office"), check("the other one", () => headSays(T.count("1 member", "{} members", 10), "WhatsApp", "+52 55 1234 5678")), check("a few are over the entry", () => count("news-strip") === 1 && Math.abs(tour.find("messages").fromEnd) < 1), shot("01b-the-other"),
            pablo, check("the only one of its network", () => Chat.detail.endsWith(" · Telegram") && Chat.detail.startsWith(T.fill("last seen {}", ""))), shot("01c-last-seen"),
            open("beeper-1", "noor"), check("through another one", () => headSays("Signal", T.fill("via {}", "Beeper"))), shot("02-through-beeper"),
            open("beeper-1", "loft"), check("a network in no table", () => !Chat.detail.includes("carrier-pigeon")), shot("02b-unknown-network"),
            [() => { before = asked("chat_details"); }, 10], open("matrix-1", "room"), check("not asked where it cannot tell", () => asked("chat_details") === before && headSays("Matrix", "@lucia:example.org")), shot("02c-matrix"),
            readers, [() => { places = headPlaces(); }, 10], say("bridges down"), until(() => Chat.detailTone === "trouble"), check("not connected", () => headSays(T.of("Offline")) && headPlaces() === places), shot("03-offline"),
            say("recording"), until(() => Chat.detailTone === "lively"), check("what goes on is said first", () => headPlaces() === places), shot("03b-recording"), until(() => Chat.detailTone === "trouble"),
            say("bridges up"), until(() => Chat.detailTone === "plain"), check("as before", () => headPlaces() === places && asked("chat_details") === before + 1),

            // What is new begins with a line, once, though it is read at once.
            open("whatsapp-1", "team"), until(() => count("news-strip") === 1), check("a little under the top", () => newsAt() > 40 && newsAt() < 120), shot("04-unread"),
            until(() => chatNamed("team")?.unread === 0 || narrow), open("whatsapp-1", "team"), check("still there while it is open", () => count("news-strip") === 1),

            // It takes its time.
            pablo, say("late"), open("whatsapp-1", "voices"), check("it says so", () => Chat.says === "loading" && count("chat-loading") === 1), shot("05-loading"), until(() => Chat.says === ""), wait(300), check("and then not", () => count("chat-loading") === 0 && every.count > 0),

            // What is written stays with its answer, though the service goes
            // away meanwhile, and when that message is deleted.
            marta, pull("a", 90), lift(), tap("entry"), type(kept), check("written", holds),
            pablo, check("not here", () => entry().text === "" && Chat.reply.id === undefined), say("restart"), marta, check("there", holds),
            until(away), check("without the service", holds), until(() => !away()), wait(800), check("and with it again", holds), shot("06-after-a-reconnection"),
            pablo, check("in the list", () => narrow || draftOf("marta") === kept), marta, check("once more", holds),
            [() => { Chat.remove("a", true); }, 400], check("nothing to answer any more", () => Chat.reply.id === undefined && entry().text === kept), shot("07-answered-one-deleted"),
            [() => { entry().clear(); }, 1500], check("and nothing waits", () => drafts().length === 0),

            // With a mouse, two clicks answer.
            ...goTo("b"), [() => { tour.tapTwice("bubble", nthOf("bubble", "b")); }, 400], check("answered", () => Chat.reply.id === "b"), shot("08-two-clicks"), tap("bar-cancel"), check("not any more", () => Chat.reply.id === undefined),
        ];
    }

    // What the interface says, for the steps below.
    property var said: []
    Connections {
        target: App
        function onToast(text) { root.said.push(text); }
        function onOffered(text) { root.said.push(text); }
    }
    function saidLast(english) { return root.said[root.said.length - 1] === T.of(english); }
    // What did not work because a network is not reached.
    function unreached(action) { return T.of(action) + ": " + T.of("no connection"); }
    function saidUnreached(action) { return root.said[root.said.length - 1] === unreached(action); }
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
        const fling = speed => [() => { tour.find("messages").flick(0, speed); }, 900];
        return [
            until(() => count("chat-row") >= 6),
            check("a chat that changed while its list was on the way", () => row("Marta Gil").unread === 3), shot("80-list"),
            tap("chat-row", 0), until(() => count("bubble") > 3), wait(300),

            // Older messages that do not come are asked for again.
            [() => { Chat.loadOlder(true); }, 300],
            [() => { const view = tour.find("messages"); view.stuck = false; view.positionViewAtEnd(); }, 300],
            check("it says that it failed, over the messages", () => Chat.says === "failed" && count("chat-failed") === 1 && root.said.length === 0),
            check("and there may be more", () => Chat.more && tour.find("messages").count === 40), shot("81-history-failed"),
            until(() => !Chat.loading), [() => { Chat.loadOlder(true); }, 500], until(() => !Chat.loading), [() => { Chat.loadOlder(true); }, 500], until(() => !Chat.loading),
            check("every message is there", () => tour.find("messages").count === 104), shot("82-history"),
            [() => { tour.find("messages").toEnd(); }, 400],

            // A chat with little stored, scrolled as a finger does: its last
            // page is short, and the phone sleeps when it is asked for more.
            ...leaveChat(), tap("chat-row", 1), until(() => tour.find("messages").count === 40), wait(400), [() => { root.said = []; }, 10],
            fling(6000), until(() => tour.find("messages").count === 44), wait(300),
            [() => { const view = tour.find("messages"); view.cancelFlick(); view.stuck = false; view.positionViewAtEnd(); }, 300],
            check("it says that there is no more, where it ends", () => root.said.length === 0 && Chat.says === "failed"), shot("82b-short-history"),
            until(() => !Chat.loading), check("but there may be", () => Chat.more),
            fling(-900), fling(6000), until(() => !Chat.more),
            check("and scrolling asked again", () => root.said.length === 0 && Chat.says === ""), ...leaveChat(), tap("chat-row", 0), until(() => tour.find("messages").count === 40), wait(400),

            // A text that is not taken is back in the entry, with its reply.
            ...hold("bubble", -1), tap("menu-entry", 0), type(written), enter(),
            until(() => entry().text === written), check("with its reply", () => Chat.reply.id === "m13"),
            check("it says why", () => saidUnreached("Could not send the message")), wait(200), shot("83-text-back"),
            enter(), wait(500), check("the second time it is taken", () => entry().text === "" && Chat.reply.id === undefined), shot("84-text-sent"),
            // The next note waits until this one has gone.
            wait(3000), type("odd"), enter(), until(() => entry().text === "odd"), wait(300), shot("85-not-understood"),
            check("it says that too", () => root.said[root.said.length - 1] === T.of("Could not send the message") + ": " + T.fill("the background service gave an answer that is not understood: {}", "something_new")),
            [() => { entry().clear(); }, 100],

            // The daemon goes away in a call, while something is being written.
            type("cut"), enter(), type(written), [() => { root.openings = 0; }, 10],
            until(() => Calls.phase === "ringing"), tap("call-accept"), wait(900), check("the call is on", () => Calls.active && Calls.phase === "going"), shot("86-call"),
            until(() => !Calls.active), wait(300), shot("87-gone"),
            check("the daemon is out of reach", () => Accounts.notice === T.of("Background service not reachable")),
            until(() => tour.find("bubble", -1).message.message === "missed"), wait(300), shot("88-back"),
            check("what was being written is still there", () => entry().text === written && root.openings === 0),
            check("the call is over", () => !Calls.active),

            // It comes back as another version.
            [() => { entry().clear(); }, 50], type("newer"), enter(), wait(600), ...leaveChat(),
            until(() => Accounts.notice === T.of("The background service is from another version of Confluence. Restart it or the device.")), wait(300), shot("89-other-version"),
        ];
    }
    function closeDialogIfAny() {
        return [() => {
            if (outOf() !== "")
                tour.tap(outOf(), -1);
        }, 400];
    }

    // The settings of the appearance, in light and with colours.
    function looks() {
        return [
            until(() => count("chat-row") >= 6), tap("chat-row", 0), until(() => count("bubble") > 3), wait(300), tap("to-end"), wait(300),
            act("appearance"), tap("scheme", 1), shot("70-light"),
            pickTheme("Rose"), shot("71-rose"), closeAll(), shot("72-rose-chat"),
            act("appearance"), pickTheme("Ocean"), closeAll(), shot("73-ocean-chat"),
            act("appearance"), tap("scheme", 2), pickTheme("Sunset"), closeAll(), shot("74-sunset-chat"),
            [() => { Theme.applyPreset("System"); Theme.set("wallpaper", tour.option("PHOTO")); Theme.set("text_percent", 130); Theme.set("radius", 4); }, 500], shot("75-wallpaper-large-text"),
            check("the accent of Plasma", () => String(Theme.accent) === "#c83c8c"),
            act("appearance"), tap("color-accent"), shot("76-colour"), tap("color-cancel"), closeAll(),

            // The animations, with the switch and as the system has them.
            [() => { Theme.applyPreset("System"); Theme.set("wallpaper", undefined); Theme.set("text_percent", 100); Theme.set("radius", undefined); }, 300],
            check("they move at first", () => Motion.on && Motion.normal === 180 && Motion.media === "always" && count("moving-picture") === 1),
            act("appearance"), reveal("media-motion"), shot("77-motion"), tap("motion", 2),
            check("off", () => !Motion.on && Motion.quick + Motion.normal + Motion.slow === 0 && Motion.media === "tap"), shot("77b-motion-off"), closeAll(),
            check("the sticker waits", () => count("moving-picture") === 0 && count("play-mark") === 1), shot("78-sticker-waits"),
            tap("play-mark"), check("a tap plays it", () => count("moving-picture") === 1 && count("play-mark") === 0), shot("78b-sticker-plays"),
            until(() => count("play-mark") === 1), check("three times", () => count("moving-picture") === 0),
            act("appearance"), reveal("media-motion"), tap("media-motion", 2), closeAll(),
            check("never", () => Motion.media === "never" && count("moving-picture") + count("play-mark") === 0), shot("79-sticker-still"),
            [() => { Theme.set("media_motion", undefined); Theme.set("motion", "system"); }, 300], check("on again", () => Motion.on),
            [() => { tour.write(tour.option("PLASMA"), "[Colors:Selection]\nBackgroundNormal=200,60,140\n[KDE]\nAnimationDurationFactor=0\n"); }, 300],
            until(() => !Motion.on), act("appearance"), reveal("media-motion"), check("it says that the system has them off", () => tour.find("choice-subtitle") !== null), shot("79b-system-off"),
            tap("motion", 1), check("the user wins", () => Motion.on && Motion.quick === 120 && tour.find("choice-subtitle") === null), closeAll(),
            // The other interface saves the file while this one is open.
            [() => { tour.write(tour.option("LOOK"), JSON.stringify({ scheme: "light", accent: "#123456", text_percent: 130, radius: 4, pattern: "doodles", tails: "drawn", other: "kept" })); }, 500],
            check("a change from outside", () => !Theme.dark && String(Theme.accent) === "#123456" && Theme.pattern === "doodles" && Theme.drawnTails), shot("79c-changed-outside"),
            scheme("dark"),
        ];
    }

    // A theme of the row there is of them.
    function pickTheme(name) {
        const nth = () => Theme.presets.findIndex(theme => theme.name === name);
        return [() => {
            const row = tour.find("presets"), item = tour.find("preset", nth());
            row.contentX = Math.max(0, Math.min(item.mapToItem(row.contentItem, 0, 0).x + item.width / 2 - row.width / 2, row.contentWidth - row.width));
            tour.tap("preset", nth());
        }, 450];
    }
    // Along the line of a row, to a part of it.
    function slide(name, part) {
        return [() => {
            for (let n = 0, item; (item = tour.find("slider", n)); ++n) {
                let owner = item;
                while (owner && owner.objectName !== name)
                    owner = owner.parent;
                if (!owner)
                    continue;
                tour.off((part - 0.5) * (item.width - 20), 0);
                tour.tap("slider", n);
                return;
            }
            return false;
        }, 350];
    }
    function whole(...names) {
        return check("nothing is cut: " + names.join(), () => names.every(name => {
            const item = tour.find(name);
            return item && !item.truncated && tour.overflow(name) === "";
        }));
    }

    // One message after another in every way there is: with keys, with emoji, and
    // spoken. And how all of it looks, seen while that is chosen.
    function writing() {
        const entry = () => tour.find("entry"), view = () => tour.find("messages");
        const is = look => check("it is " + (look || "nothing"), () => Recorder.look === look);
        const type_ = text => [[() => { entry().clear(); entry().forceActiveFocus(); }, 50], type(text)];
        const chooses = way => [() => { Settings.set("composer.enter_sends", way); }, 300];
        const field = () => entry().mapToItem(null, 0, 0);
        const inPill = (...names) => names.every(name => {
            const pill = tour.find("pill"), item = tour.find(name), at = item?.mapToItem(pill, 0, 0);
            return item && at.x >= 0 && at.y >= 0 && at.x + item.width <= pill.width && at.y + item.height <= pill.height;
        });
        let before = 0, length = 0, sent = 0, said = 0;
        // What the Enter key does, and the two that do the same whatever it is.
        const enters = (way, sends) => {
            const words = "Con " + way;
            return [
                chooses(way), ...type_(words), key(Qt.Key_Return), check(way + " sends: " + sends, () => sends ? entry().text === "" && rows(words) === 1 : entry().text === words + "\n" && rows(words) === 0),
                ...type_(words + " y mayúsculas"), key(Qt.Key_Return, Qt.ShiftModifier), check("a line", () => entry().text === words + " y mayúsculas\n"),
                key(Qt.Key_Return, Qt.ControlModifier), check("sent", () => entry().text === "" && rows(words + " y mayúsculas") === 1),
            ];
        };
        return [
            until(() => count("chat-row") >= 9), until(() => Settings.known), [() => { App.openChat("whatsapp-1", "team"); }, 700], until(() => view().count === 40), wait(300),

            // One pill with its buttons, and the one that records beside it.
            check("one line", () => entry().text === "" && tour.find("pill").height === 44 && inPill("stickers", "entry", "attach")), check("large enough", () => fingers("stickers") && fingers("attach") && fingers("send")),
            inside("stickers", "entry", "attach", "send"), shot("w01-empty"),
            ...type_("Nos vemos a las nueve en la estación, junto a la puerta"), check("the text has the room", () => (tour.find("attach") === null) === root.narrow), shot("w02-text"),
            key(Qt.Key_Return, Qt.ShiftModifier), type("y otra línea"), check("it grows", () => tour.find("pill").height > 60), shot("w02b-lines"), [() => { entry().clear(); }, 100],

            // What the Enter key does.
            ...enters("on", true), ...enters("off", false), ...enters("auto", !root.narrow),

            // Who is answered is in it as well, with the picture.
            ...menuOf("m3"), pick("Reply"), wait(200), check("in the pill", () => inPill("bar", "bar-picture", "bar-cancel", "entry") && fingers("bar-cancel")), ...type_("¡Qué bien!"), shot("w03-reply"),
            enter(), check("it went", () => tour.find("bar") === null && newest().quoteLeads === "m3"), ...menuOf("m11"), pick("Reply"), check("without one", () => tour.find("bar") && tour.find("bar-picture") === null), shot("w03b-reply-own"), tap("bar-cancel"),

            // Held: it lasts for as long as that, and is sent.
            [() => { sent = asked("send_media"); root.said = []; tour.press("send"); }, 1600], is("held"), check("it can go on without the finger", () => tour.find("record-lock").opacity === 1 && tour.find("send").rim === -4), whole("record-hint-words", "record-lock", "record-time"),
            check("bars", () => Recorder.levels.length >= 10 && tour.find("record-bars").width >= 18), check("the others are told", () => lastAsked("typing")?.voice && lastAsked("typing").active), shot("w10-held"),
            [() => { tour.move(-60, 0); }, 150], check("the hint goes", () => Recorder.hint > 0.3 && Recorder.hint < 0.5), shot("w11-sliding"),
            [() => { tour.move(-60, 0); }, 300], is(""), check("it says so", () => saidLast("Recording cancelled")), shot("w12-cancelled"), [() => { tour.release(); }, 300], check("nothing was sent", () => asked("send_media") === sent), wait(3000),
            [() => { tour.press("send"); }, 1500], [() => { length = Recorder.elapsed; tour.release(); }, 10], until(() => newest().kind === "voice"), check("as long as it was held", () => Math.abs(lastAsked("send_media").media.duration_ms - length) < 300), is(""),

            // Let go of too soon, or only touched.
            [() => { root.said = []; tour.press("send"); }, 450], [() => { tour.release(); }, 200], check("too short", () => saidLast("Recording too short") && Recorder.look === ""), wait(3000),
            tap("send"), is("runs"), tap("record-discard"), is(""), check("where the keys were", () => entry().activeFocus === !root.narrow),
            // Up, it goes on without the finger. The system may take that away.
            [() => { tour.press("send"); }, 500], [() => { tour.move(0, -70); }, 200], is("runs"), [() => { tour.release(); }, 200], is("runs"), inside("record-discard", "record-turn", "send"), check("large enough", () => fingers("record-discard") && fingers("record-turn") && fingers("send")),
            check("in the pill", () => inPill("record-discard", "record-time", "record-bars", "record-turn")), wait(3200), shot("w13-locked"), tap("record-discard"),
            [() => { tour.press("send"); }, 500], [() => { tour.cancel(); }, 200], is("runs"),

            // It rests, and can be heard as far as it got.
            wait(1200), tap("record-turn"), is("paused"), wait(300), [() => { length = Recorder.elapsed; }, 700], check("it counts no more", () => Recorder.elapsed === length && Recorder.levels.length === 0 && Recorder.waveform.length === 64),
            check("nor are they told", () => lastAsked("typing").voice && !lastAsked("typing").active), whole("record-time"), check("large enough", () => fingers("record-listen")), shot("w14-paused"),
            tap("record-listen"), until(() => Player.take && Player.playing && Player.position > 300), check("nobody else knows", () => Player.track === "" && tour.find("player-bar") === null), shot("w15-heard"),
            until(() => !Player.playing), is("paused"), check("nothing follows", () => Player.track === ""), tap("record-bars"), until(() => Player.playing), check("from the middle", () => Player.position >= length * 0.4),
            tap("record-turn"), is("runs"), check("it is quiet for that", () => !Player.playing && !Player.take), wait(1000), check("it goes on", () => Recorder.elapsed > length + 400), tap("record-turn"), is("paused"), wait(300), [() => { length = Recorder.elapsed; }, 10],
            [() => { before = newest().message; }, 10], tap("send"), until(() => newest().message !== before && newest().kind === "voice"), wait(300), is(""), [() => { if (Math.abs(newest().length - length) > 60) console.warn("[tour] recorded", length, "sent", newest().length); }, 10], check("as long as what was recorded", () => Math.abs(newest().length - length) < 150), shot("w16-sent"),
            [() => { before = newest().message; }, 10], ...tapMessage("play", () => before), until(() => Player.message === before && Player.playing && Player.position > 200), check("all of it is there", () => Player.times.endsWith("/ " + App.clock(length))), shot("w17-sent-and-heard"), until(() => !Player.playing), wait(300),
            // Another chat while it rests: it is kept, and heard there too.
            [() => { tour.find("send").forceActiveFocus(); }, 100], key(Qt.Key_Space), is("runs"), wait(1200), tap("record-turn"), is("paused"), [() => { App.openChat("whatsapp-1", "marta"); }, 700], is(""), [() => { App.openChat("whatsapp-1", "team"); }, 900], is("kept"),
            check("nothing to go on with", () => tour.find("record-turn") === null), tap("record-listen"), until(() => Player.take && Player.playing), shot("w18-kept"), tap("record-discard"), check("and quiet", () => !Player.playing), is(""),

            // Emoji, where the cursor is.
            tap("stickers"), until(() => tour.find("sticker-cell")), wait(400), check("the way back to the keyboard", () => tour.find("stickers").name === "keyboard" && !entry().activeFocus), shot("w20-stickers"),
            tap("sticker-tab", 0), check("emoji", () => count("emoji-cell") > 20 && tour.find("sticker-cell") === null), shot("w21-emoji"), [() => { entry().text = "ab"; entry().cursorPosition = 1; }, 50],
            tap("emoji-cell", 2), tap("emoji-group", 3), tap("emoji-cell", 0), check("in their place", () => entry().text.length === 6 && entry().text.startsWith("a") && entry().text.endsWith("b") && !entry().activeFocus), shot("w22-emoji-written"),
            tap("sticker-field"), type("gato"), wait(200), check("found by a word", () => count("emoji-cell") > 3 && count("emoji-cell") < 20), shot("w23-emoji-found"), key(Qt.Key_Escape), tap("sticker-tab", 1), check("its stickers", () => tour.find("sticker-cell") !== null && tour.find("emoji-cell") === null),
            tap("stickers"), wait(300), check("back to the entry", () => entry().activeFocus && tour.find("stickers").name === "confluence-sticker-symbolic"), [() => { entry().clear(); }, 50],

            // The setting.
            act("settings"), ...turnTo("general"), reveal("composer.enter_sends"), check("as it is", () => tour.find("composer.enter_sends").chosenTitle === T.of("Automatic")), shot("w30-general"),
            tap("composer.enter_sends"), offers("three ways", ["Automatic", "Always", "Never"]), pick("Never"), check("chosen", () => Settings.value("composer.enter_sends") === "off"), chooses("auto"),

            // The look, with what it does on top.
            ...turnTo("appearance"), check("a few messages", () => tour.find("look-preview").height === 180 && tour.find("look-pattern") !== null && count("preset-worn") === 1), shot("w31-look"),
            pickTheme("Ocean"), check("worn", () => Theme.worn === "Ocean" && count("preset-worn") === 1), pickTheme("Ocean"), check("still", () => Theme.worn === "Ocean"), shot("w32-ocean"),
            [() => { tour.tap("scheme", Theme.dark ? 1 : 2); }, 400], shot("w33-other-scheme"), tap("scheme", 0),
            reveal("text-size"), slide("text-size", 0.46), check("larger", () => Theme.messageScale === 1.3), shot("w34-text-130"), slide("text-size", 1), check("the largest", () => Theme.messageScale === 2), shot("w35-text-200"),
            slide("text-size", 3 / 13), check("as it was", () => Theme.messageScale === 1 && Theme.look.text_percent === 0), slide("corners", 0), check("square", () => Theme.radius === 0), reveal("tails"), tap("tails", 1), check("tails", () => Theme.drawnTails), reveal("time-always"), tap("time-always"), check("the time", () => Theme.timeAlways), shot("w36-square"),
            reveal("wallpaper-dim"), check("it waits for a picture", () => tour.find("slide-subtitle").text === T.of("Needs a background picture") && !tour.find("wallpaper-dim").enabled), shot("w37-no-picture"),
            [() => { Theme.set("wallpaper", tour.option("PHOTO")); }, 600], slide("wallpaper-dim", 0.75), check("darker", () => Theme.wallpaperDim === 45 && Math.abs(tour.find("look-pattern-dim").opacity - 0.45) < 0.01), check("the pattern waits instead", () => !tour.find("pattern-row").enabled), shot("w38-dimmed"),
            closeAll(), check("so is the conversation", () => root.narrow && !App.chatShown || Math.abs(tour.find("chat-pattern-dim").opacity - 0.45) < 0.01), shot("w39-dimmed-chat"),
            act("appearance"), reveal("restore"), tap("restore"), check("asked first", () => questionSays() === T.of("Restore the look to its defaults?") + "\n"), shot("w40-restore"), key(Qt.Key_Return), check("the key says no", () => questionSays() === "" && Theme.radius === 0),
            tap("restore"), tap("ask-accept"), check("as at first", () => Theme.wallpaper === "" && Theme.worn === "System" && Theme.radius === 16 && !Theme.drawnTails && !Theme.timeAlways && Theme.wallpaperDim === 0), shot("w41-restored"), closeAll(),
        ];
    }

    // What the stickers on screen are shown from: those of the panel, or of the
    // manager, whichever is open.
    function stock() { return tour.find("sticker-shelf")?.parent.view ?? null; }
    // The stickers that are in sight, as they lie.
    function stickerAt(nth) {
        const shelf = tour.find("sticker-shelf"), seen = [];
        for (let n = 0, item; (item = tour.find("sticker-cell", n)); ++n) {
            const y = item.mapToItem(shelf, 0, item.height / 2).y;
            if (y > 0 && y < shelf.height)
                seen.push({ n: n, item: item });
        }
        seen.sort((a, b) => a.item.y - b.item.y || a.item.x - b.item.x);
        return seen[nth ?? 0]?.n ?? -1;
    }
    function tapSticker(nth) { return [() => { tour.tap("sticker-cell", stickerAt(nth)); }, 450]; }
    function holdSticker(nth) { return [[() => { tour.press("sticker-cell", stickerAt(nth)); }, 1000], [() => { tour.release(); }, 250]]; }
    // The nth item of a name that is in the heading of a section: the one on
    // top, or one that is in sight under it.
    function inHead(name, section, network) {
        const shelf = tour.find("sticker-shelf");
        for (let n = 0, item; (item = tour.find(name, n)); ++n) {
            let head = item;
            while (head && head.section?.key === undefined)
                head = head.parent;
            const y = head?.mapToItem(shelf, 0, head.height / 2).y;
            if (head?.section.key === section && (head.objectName === "section-head" || y > 0 && y < shelf.height) && (!network || item.mark.network === network))
                return n;
        }
        return -1;
    }
    function markOf(section, network) { return tour.find("network-mark", inHead("network-mark", section, network))?.mark ?? null; }
    function tapMark(section, network) { return [() => { tour.tap("network-mark", inHead("network-mark", section, network)); }, 450]; }
    function goToSection(section) { return [() => { stock().turnTo(section); }, 400]; }
    // Along the line of packs, to one of them.
    function tapTab(starts) {
        const nth = () => {
            for (let n = 0, item; (item = tour.find("sticker-tab", n)); ++n)
                if (item.tab.startsWith(starts))
                    return n;
            return -1;
        };
        return [[() => {
            const strip = tour.find("sticker-strip");
            for (let row = 0; row < strip.count; ++row) {
                strip.positionViewAtIndex(row, ListView.Contain);
                if (strip.itemAtIndex(row).tab.startsWith(starts))
                    return;
            }
            return false;
        }, 100], [() => { tour.tap("sticker-tab", nth()); }, 450]];
    }
    // Of the panel or the manager, every text but the titles of the packs.
    function nothingCut(where) {
        const names = ["section-head", "section-line", "pack-failure", "sticker-grouping", "sticker-add", "manager-grouping", "manager-select", "picked-count", "add-to", "take-out", "delete-picked", "sync-toggle",
            "sticker-preview", "ask-accept", "toast"];
        const cut = (item, found) => {
            for (const child of item.children) {
                if (!child.visible)
                    continue;
                if (child.truncated && child.objectName !== "section-title")
                    found.push("cut: " + child.text);
                cut(child, found);
            }
            return found;
        };
        return check("nothing is cut: " + where, () => {
            let found = [];
            for (const name of names)
                for (let n = 0, item; (item = tour.find(name, n)); ++n) {
                    const wide = tour.overflow(name, n);
                    found = cut(item, wide === "" ? found : found.concat(wide));
                }
            if (found.length > 0)
                console.warn("[tour]", found.join("\n"));
            return found.length === 0;
        });
    }
    // Where there are only stickers with the name of their pack.
    function withoutPacks() {
        return [
            tap("stickers"), until(() => tour.find("sticker-cell")), wait(300), check("no choice and no marks", () => count("sticker-grouping") + count("network-mark") === 0 && stock().keys().includes("pack:Caritas")), nothingCut("the panel"), shot("n23-panel-without-packs"),
            ...holdSticker(), shot("n23-preview-without-packs"), key(Qt.Key_Escape), tap("stickers"),
            act("stickers"), wait(300), check("nor there", () => count("manager-grouping") + count("network-mark") === 0), nothingCut("the manager"), shot("n23-manager-without-packs"),
            goToSection("pack:Caritas"), [() => { tour.tap("section-more", inHead("section-more", "pack:Caritas")); }, 450], offers("nowhere to move it to", ["Select all of this pack"]), key(Qt.Key_Escape), closeDialog(),
        ];
    }

    // Packs and folders of stickers: the panel, the preview and the manager.
    function stickers() {
        const marta = [() => { App.openChat("whatsapp-1", "marta"); }, 700];
        const keys = () => stock().keys().join();
        const times = text => tour.read(tour.option("LOG")).split(text).length - 1;
        // How many were on their way at the same time, at the most.
        const together = () => Math.max(0, ...tour.read(tour.option("LOG")).split("\n").filter(line => line.startsWith("a pack is asked for:")).map(line => Number(line.split(" ").pop())));
        const looks = (section, telegram, whatsapp) => () => (!telegram || markOf(section, "telegram")?.look === telegram) && (!whatsapp || markOf(section, "whatsapp")?.look === whatsapp);
        const gaps = () => { let some = 0; for (let n = 0, item; (item = tour.find("sticker-cell", n)); ++n) some += item.gap; return some; };
        const here = section => stock().about(section).stickers.length;
        const way = (name, id) => narrow && name === "sticker-grouping"
            ? [tap(name), [() => { tour.tap("menu-entry", ["pack", "folder", "all"].indexOf(id)); }, 500]] : [[() => { tour.tap(name, ["pack", "folder", "all"].indexOf(id)); }, 450]];
        const grouped = (name, id) => [...way(name, id), until(() => stock().grouping === id && Settings.value("stickers.grouping") === id), wait(200)];
        // Its menu: held under a finger, or with the other button of a mouse.
        const menuOfHead = () => narrow ? [[() => { tour.press("section-title", inHead("section-title", stock().head.key)); }, 1000], [() => { tour.release(); }, 400]] : [[() => { tour.tapOther("section-title", inHead("section-title", stock().head.key)); }, 500]];
        const more = section => [() => { tour.tap("section-more", inHead("section-more", section)); }, 450];
        const eachItsMark = check("each its mark", () => looks("pack:telegram:office", "full", "ring")() && looks("pack:telegram:mine", "full", "busy")() && looks("pack:telegram:waves", "full", "refused")());
        let before = 0;
        return [
            until(() => count("chat-row") >= 6), marta,
            tap("stickers"), until(() => tour.find("sticker-cell")), wait(500), shot("n23-panel-by-pack"), check("a section for each pack and one for the rest", () => keys() ===
                "recent,favorites,pack:telegram:cats,pack:telegram:dogs,pack:telegram:office,pack:telegram:mine,pack:telegram:waves,pack:telegram:birds,pack:telegram:old,pack:telegram:tiny,pack:telegram:masks,pack:local:signs,pack:telegram:off,loose"),
            check("as tall as it says", () => tour.find("sticker-shelf").parent.height === (narrow ? 230 : 170) && tour.find("sticker-cell").side === (narrow ? 84 : 72) && tour.find("sticker-cell").width >= tour.find("sticker-cell").side), check("large enough", () => !narrow || ["sticker-tab", "sticker-grouping", "sticker-add", "sticker-source"].every(fingers)), nothingCut("by pack"),

            // What is not here has its place, and comes when it is near.
            check("nobody asked for it", () => times("telegram:dogs") === 0), ...tapTab("pack:telegram:dogs"), check("it is the one in sight", () => stock().head.key === "pack:telegram:dogs" && stock().current === "pack:telegram:dogs" && here("pack:telegram:dogs") === 0),
            check("grey places", () => gaps() >= 8), shot("n23-panel-placeholders"), nothingCut("a long title"), until(() => here("pack:telegram:dogs") === 30), wait(300), check("nothing moved", () => stock().head.key === "pack:telegram:dogs"), shot("n23-panel-downloaded"),
            ...tapTab("pack:telegram:birds"), until(() => tour.find("pack-failure")), check("it is not told twice", () => tour.find("toast") === null), nothingCut("one that failed"), shot("n23-panel-failed"),
            tap("pack-failure"), check("again", () => tour.find("pack-failure") === null), until(() => here("pack:telegram:birds") === 9), wait(200), shot("n23-panel-tried-again"), check("two at a time at the most", () => together() > 0 && together() <= 2),

            // One of the account and copied, one that works, and one that is
            // not possible.
            ...(narrow ? [goToSection("pack:telegram:office"), [() => { tour.find("sticker-shelf").contentY += 90; }, 300], eachItsMark, check("large enough", () => fingers("network-mark")), nothingCut("the marks"), shot("n23-heading-states")] : []),
            goToSection("pack:telegram:office"), tapMark("pack:telegram:office", "telegram"), check("it asks", () => questionSays().startsWith(T.fill("Remove this pack from your {} account?", "Telegram"))), nothingCut("the question"), shot("n23-remove-native-ask"), tap("ask-cancel"), check("nothing was asked for", () => asked("set_pack_network") === 0),
            tapMark("pack:telegram:office", "whatsapp"), until(() => tour.find("toast-act")), check("at once", () => lastAsked("set_pack_network").present === false && looks("pack:telegram:office", "full", "busy")()), nothingCut("the note"), shot("n23-taken-off"),
            until(looks("pack:telegram:office", "full", "out")), shot("n23-taken-out"), tap("toast-act"), check("back again", () => lastAsked("set_pack_network").present === true && lastAsked("set_pack_network").pack === "telegram:office"), until(looks("pack:telegram:office", "full", "ring")),
            // Two in a row leave the same words: what is taken back is the last.
            goToSection("pack:telegram:cats"), tapMark("pack:telegram:cats", "whatsapp"), until(() => tour.find("toast-act")),
            goToSection("pack:telegram:office"), tapMark("pack:telegram:office", "whatsapp"), until(looks("pack:telegram:office", "full", "out")), check("both were", () => lastAsked("set_pack_network").present === false && lastAsked("set_pack_network").pack === "telegram:office" && tour.find("toast-act") !== null),
            tap("toast-act"), check("the last one", () => lastAsked("set_pack_network").present === true && lastAsked("set_pack_network").pack === "telegram:office"), until(looks("pack:telegram:office", "full", "ring")), check("no other note", () => tour.find("toast") === null),
            goToSection("pack:telegram:cats"), check("the first one stays off", looks("pack:telegram:cats", "full", "out")), tapMark("pack:telegram:cats", "whatsapp"), until(looks("pack:telegram:cats", "full", "ring")),
            goToSection("pack:telegram:waves"), [() => { root.said = []; before = asked("set_pack_network"); }, 10], tapMark("pack:telegram:waves", "whatsapp"), check("why not", () => root.said.join() === "WhatsApp does not take stickers this long" && asked("set_pack_network") === before), nothingCut("why not"), shot("n23-refused"),
            tapMark("pack:telegram:waves", "whatsapp"), check("then it is tried", () => asked("set_pack_network") === before + 1), until(looks("pack:telegram:waves", "full", "refused")), wait(3500),

            // Only what stands for one thing.
            ...tapTab("only:mood:"), check("the packs that have some", () => stock().chosen.startsWith("only:mood:") && stock().keys().length < 14), shot("n23-panel-a-mood"), ...tapTab("only:mood:"), check("all of them", () => stock().chosen === "" && stock().keys().length === 14),

            // By folders, and all of them together.
            ...(narrow ? [tap("sticker-grouping"), offers("three ways", ["By pack", "By folder", "All together"]), shot("n23-panel-grouping-menu"), key(Qt.Key_Escape)] : []),
            ...grouped("sticker-grouping", "folder"), check("the fixed ones first", () => keys() === "favorites,recent,folder:installed,folder:mine,folder:premium,folder:archived,folder:emoji,folder:masks,loose,folder:user:1"), nothingCut("by folder"), shot("n23-panel-by-folder"),
            goToSection("loose"), check("a pack that is nowhere is with them, after them", () => stock().about("loose", 1).title === "De otra época" && stock().about("loose", 0).title === ""), nothingCut("the loose ones"), shot("n23-panel-loose-packs"),
            goToSection("folder:user:1"), check("some of it is there", looks("folder:user:1", "half", "half")), nothingCut("a folder"), shot(narrow ? "n23-folder-half" : "n23-panel-folder-half"),
            tapMark("folder:user:1", "telegram"), check("the rest too", () => lastAsked("set_pack_network").present && lastAsked("set_pack_network").folder === "user:1"), until(looks("folder:user:1", "full")), shot("n23-folder-whole"),
            tapMark("folder:user:1", "telegram"), check("it asks once", () => questionSays().startsWith(T.fill2("Remove {} packs from your {} account?", "2", "Telegram"))), shot("n23-folder-ask"), tap("ask-cancel"),
            ...menuOfHead(), offers("what can be done with one's own", ["Rename…", "Delete folder"]), shot("n23-folder-menu"), key(Qt.Key_Escape),
            ...grouped("sticker-grouping", "all"), check("one grid", () => keys() === "recent,everything"), goToSection("everything"), nothingCut("all together"), shot("n23-panel-all"), ...grouped("sticker-grouping", "pack"),

            // Escape and Back leave what is looked for, then the panel, and
            // only then the chat.
            tap("sticker-field"), type("perros"), wait(200), check("found by the name of the pack", () => keys() === "found" && stock().shown().length === 30), shot("n23-panel-search"), key(Qt.Key_Escape), check("not looked for", () => stock().query === "" && stock().keys().length === 14),
            type("nada de eso"), wait(200), check("nothing", () => stock().empty), shot("n23-panel-nothing"), key(Qt.Key_Back), key(Qt.Key_Back), check("the panel went", () => tour.find("sticker-shelf") === null && App.chatShown), ...(narrow ? [key(Qt.Key_Back), check("and then the chat", () => !App.chatShown), marta] : []),
            tap("stickers"), until(() => tour.find("sticker-cell")), wait(300),

            // Of one network.
            tap("sticker-source"), shot("n23-panel-networks"), check("one line for each", () => entries().length === stock().sources.length && entries()[0] === T.of("All networks")), pick("WhatsApp"), check("only its stickers", () => stock().source === "whatsapp" && !keys().includes("birds")), nothingCut("one network"), shot("n23-panel-one-network"),
            tap("sticker-source"), [() => { tour.tap("menu-entry", 0); }, 450],

            // One of them seen large.
            goToSection("pack:telegram:office"), ...holdSticker(), check("what can be done", () => ["preview-send", "preview-favorite", "preview-save", "preview-delete"].every(fingers)), nothingCut("the preview"), shot("n23-preview"),
            tap("preview-favorite"), wait(200), check("it is one", () => lastAsked("set_sticker_favorite").favorite && tour.find("preview-favorite").name === "star"), shot("n23-preview-favourite"), tap("preview-favorite"),
            tap("preview-save"), shot("n23-preview-save"), check("where it is not yet", () => entries().join() === "Matrix"), [() => { root.said = []; }, 10], pick("Matrix"), until(() => root.said.length > 0), check("saved", () => saidLast("Sticker saved") && lastAsked("file_sticker").network === "matrix"),
            tap("preview-delete"), check("it asks first", () => questionSays().startsWith(T.of("Delete the sticker?"))), nothingCut("the question about it"), shot("n23-preview-delete"), tap("ask-cancel"), check("still there", () => tour.find("sticker-preview") !== null && asked("remove_sticker") === 0),
            [() => { before = count("bubble"); }, 10], tap("preview-send"), wait(500), check("sent, and the panel stays", () => asked("send_sticker") === 1 && tour.find("sticker-preview") === null && tour.find("sticker-shelf") !== null), shot("n23-sent"), tap("stickers"), wait(300),

            // The manager.
            act("stickers"), wait(400), check("the same sections", () => stock().keys().length === 14 && stock().managing), nothingCut("the manager"), shot("n23-manager-by-pack"), check("large enough", () => !narrow || ["manager-add", "manager-more", "manager-select", "manager-grouping", "section-more", "network-mark"].every(fingers)),
            tapSticker(), check("a tap shows it", () => tour.find("sticker-preview") !== null && tour.find("preview-send") === null), nothingCut("the preview there"), shot("n23-manager-preview"), key(Qt.Key_Escape), check("back to it", () => tour.find("sticker-preview") === null && stock()?.managing),
            ...(narrow ? [] : [goToSection("pack:telegram:office"), eachItsMark, shot("n23-heading-states")]),
            tap("manager-add"), shot("n23-manager-add"), key(Qt.Key_Escape), tap("manager-more"), offers("nothing to take back yet", ["Export to a file…", "Select all shown"]), shot("n23-manager-menu"), key(Qt.Key_Escape),

            // What is selected, and what can be done with it.
            tap("manager-select"), check("a tap selects from now on", () => stock().selecting && tour.find("picked-count") === null), shot("n23-manager-nothing-selected"), tap("manager-select"), check("it was left", () => !stock().selecting),
            ...holdSticker(), check("one", () => stock().picked.length === 1), tapSticker(1), check("two", () => stock().picked.length === 2 && tour.find("picked-count").text === T.fill("{} selected", 2)), check("three buttons", () => ["add-to", "take-out", "delete-picked"].every(fingers)), nothingCut("the selection"), shot("n23-manager-selected"),
            tap("add-to"), check("the three networks", () => entries().length === 3), shot("n23-manager-add-to"), key(Qt.Key_Escape), check("still selected", () => stock().picked.length === 2),
            [() => { Chat.sendText("offline"); root.said = []; }, 500], tap("add-to"), pick("Matrix"), check("it says what is not connected", () => saidLast(T.fill("{} is not connected: the stickers were not added", "Matrix")) && stock().picked.length === 2), check("above what can be done", () => tour.find("toast").mapToItem(null, 0, 0).y + tour.find("toast").height < tour.find("add-to").mapToItem(null, 0, 0).y), shot("n23-manager-not-connected"), [() => { Chat.sendText("online"); }, 3300],
            tap("take-out"), shot("n23-manager-take-out"), key(Qt.Key_Escape), tap("delete-picked"), check("it asks", () => questionSays().startsWith(T.of("Delete the stickers?"))), nothingCut("the question about them"), shot("n23-manager-delete"), key(Qt.Key_Escape), check("only the question went", () => questionSays() === "" && stock().picked.length === 2),
            key(Qt.Key_Escape), check("Escape leaves the selection first", () => stock()?.managing && !stock().selecting && stock().picked.length === 0),

            ...grouped("manager-grouping", "folder"), goToSection("folder:user:1"), check("some of it is there", looks("folder:user:1", "full", "half")), shot(narrow ? "n23-manager-folder-half" : "n23-folder-half"), ...grouped("manager-grouping", "pack"),

            // A pack goes to a folder, also to one that is made for it.
            goToSection("pack:telegram:office"), more("pack:telegram:office"), offers("of a pack", ["Move to folder…", "Select all of this pack"]), shot("n23-manager-heading-menu"), pick("Move to folder…"), offers("where to", ["Trabajo", "Para después", "New folder…", "No folder"]), shot("n23-manager-move-to-folder"),
            pick("Para después"), until(() => asked("set_pack_folder") === 1), check("there", () => lastAsked("set_pack_folder").pack === "telegram:office" && lastAsked("set_pack_folder").folder === "user:2"),
            goToSection("pack:telegram:cats"), more("pack:telegram:cats"), pick("Move to folder…"), offers("it is in none", ["Trabajo", "Para después", "New folder…"]), pick("New folder…"), type("Los que ronronean"), shot("n23-manager-new-folder"), tap("ask-accept"), until(() => asked("set_pack_folder") === 2), check("it is in it", () => lastAsked("set_pack_folder").folder === "user:3"),
            more("pack:telegram:cats"), pick("Copy link"), check("copied", () => saidLast("Link copied")), more("pack:telegram:cats"), pick("Select all of this pack"), check("all of it", () => stock().picked.length === 24), nothingCut("many"), shot("n23-manager-a-pack-selected"), key(Qt.Key_Escape),
            ...grouped("manager-grouping", "folder"), check("the new one is the last", () => keys().endsWith("folder:user:1,folder:user:2,folder:user:3")), nothingCut("its folders"), shot("n23-manager-by-folder"), goToSection("folder:user:3"), wait(200), shot("n23-manager-own-folders"),
            more("folder:user:3"), pick("Rename…"), check("as it is", () => questionSays().startsWith(T.of("Rename the folder"))), shot("n23-manager-rename"), key(Qt.Key_A, Qt.ControlModifier), type("Gatos"), tap("ask-accept"), until(() => stock().head.title === "Gatos"),
            more("folder:user:3"), pick("Delete folder"), check("it says where they go", () => questionSays() === [T.of("Delete this folder?"), T.of("The packs go back to their own folder")].join("\n")), shot("n23-manager-delete-folder"), tap("ask-accept"), until(() => !keys().includes("user:3")),
            goToSection("folder:user:1"), tapMark("folder:user:1", "telegram"), until(() => looks("folder:user:1", "out")() || looks("folder:user:1", "dim")()), wait(200), shot("n23-manager-folder-marks"),
            ...grouped("manager-grouping", "all"), nothingCut("all of them"), shot("n23-manager-all"), ...grouped("manager-grouping", "pack"), check("nothing is over the window", () => tour.find("ask-accept") === null),

            // What the user asked for is copied with the sync off.
            [() => { Chat.sendText("copies 3"); }, 400], check("it says so", () => !Library.syncOn && Library.syncText === T.fill("Copying… {} left", 3) && tour.find("sync-bar") !== null), nothingCut("copying"), shot("n23-manager-asked"), [() => { Chat.sendText("copies 0"); }, 400], check("it is over", () => Library.syncText !== "" && tour.find("sync-bar") === null),
            // Every network alike, and all of that taken back.
            tap("sync-toggle"), nothingCut("the question about the sync"), shot("n23-manager-sync-ask"), tap("ask-accept"), wait(500), check("copying", () => Library.syncOn && Library.syncText.startsWith(T.of("Copying… {} left").split("{}")[0]) && tour.find("sync-bar") !== null), shot("n23-manager-copying"),
            until(() => Library.syncText === T.of("Up to date")), check("the bar went", () => tour.find("sync-bar") === null), shot("n23-manager-alike"), tap("manager-more"), offers("now there are copies", ["Export to a file…", "Select all shown", "Remove the copies"]), shot("n23-manager-copies"),
            pick("Remove the copies"), tap("ask-accept"), check("the switch went off too", () => !Library.syncOn && Library.syncText === T.fill("Removing the copies… {} left", 14) && Library.syncCopies === 0), nothingCut("removing"), shot("n23-manager-removing"), until(() => tour.find("sync-bar") === null), closeDialog(),
            ...(narrow ? [
                [() => { tour.resize(300, 640); }, 500], tap("stickers"), until(() => tour.find("sticker-cell")), wait(300), nothingCut("the narrowest panel"), check("what is shown is what it says", () => stock().about(stock().head.key).stickers.includes(tour.find("sticker-cell", stickerAt()).sticker)), shot("n23-narrowest-panel"), tap("stickers"),
                act("stickers"), wait(300), nothingCut("the narrowest manager"), ...holdSticker(), nothingCut("the narrowest selection"), shot("n23-narrowest-manager"), key(Qt.Key_Escape), closeDialog(),
            ] : []),
        ];
    }

    // Every way to link an account, as far as the daemon goes with one that
    // stands for it: no network is asked for anything.
    function step(name) { return until(() => SignIn.step === name); }
    function add(network) { return [act("add-account"), tap("net-" + network), wait(250)]; }
    function over(what, first, second) { return check(what, () => tour.find(first).mapToItem(null, 0, 0).y < tour.find(second).mapToItem(null, 0, 0).y); }
    // Writes in place of what is in a field that has the keyboard.
    function instead(text) { return [key(Qt.Key_A, Qt.ControlModifier), type(text)]; }
    function linking() {
        const bare = check("nothing is behind it", () => !Ui.host.listed && count("instead") === 0);
        const steps = (many, now) => check(many + " steps, at " + now, () => count("step") + count("step-done") + count("step-later") === many && count("step-done") === now && count("step") === 1);
        // On the other device nobody knows how far the user is.
        const elsewhere = check("3 steps, all alike", () => count("step") === 3 && count("step-done") + count("step-later") === 0);
        return [
            until(() => tour.find("welcome")), wait(300), shot("01-welcome"), bare, scheme(tour.option("SCHEME") === "light" ? "dark" : "light"), shot("01b-welcome-other-scheme"), scheme(tour.option("SCHEME") || "dark"),
            key(Qt.Key_K, Qt.ControlModifier), check("no search over nothing", () => !tour.find("search-field")), tap("main-menu"), shot("01c-menu"), check("the keys only where there is room for them", () => entries().includes(T.of("Keyboard shortcuts")) === !narrow), key(Qt.Key_Escape),
            key(Qt.Key_Comma, Qt.ControlModifier), wait(300), check("the settings are there", () => tour.find("page-general") !== null), closeAll(),

            tap("welcome-whatsapp"), wait(250), shot("02-whatsapp"), over("what this device can do comes first", ...(narrow ? ["phone-number", "scan"] : ["scan", "phone-number"])), check("and only a phone brings its keyboard at once", () => tour.find("phone-number").activeFocus === narrow),
            tap("scan"), step("qr"), wait(200), shot("03-whatsapp-qr"), elsewhere, tap("dialog-back"), check("given up", () => SignIn.step === "idle"),
            tap("phone-number"), check("not yet", () => !tour.find("get-code").enabled), type("+34 612-345 670"), check("where that is", () => tour.find("field-prefix").text === "🇪🇸"), shot("04-whatsapp-number"),
            tap("get-code"), step("failed"), wait(200), shot("05-failed"), tap("link-again"), step("failed"), tap("link-elsewhere"), wait(200), check("what was typed is still there", () => tour.find("phone-number").text === "+34 612-345 670"),
            tap("phone-number"), key(Qt.Key_Backspace), type("1"), enter(), step("code"), wait(200), shot("06-code"), check("it says how long", () => /0:5\d|1:00/.test(shownIn("code-left"))), tap("code-copy"), check("copied", () => shownIn("code-copy") === T.of("Code copied")), shot("06b-copied"),
            step("done"), wait(100), shot("07-linked"), until(() => count("chat-row") > 0 && !tour.find("linked")), wait(500), check("no welcome any more", () => !tour.find("welcome")), shot("08-first-chats"),

            ...add("telegram"), shot("10-telegram"), ...(narrow ? [] : [tap("phone-number")]), type("15550112"), enter(), step("input"), wait(200), shot("11-telegram-code"), steps(3, 1), type("1234"), check("not yet", () => SignIn.step === "input"),
            type("5"), check("the last one sends it", () => SignIn.step !== "input"), step("done"), wait(100), shot("12-telegram-linked"), until(() => !tour.find("linked")),
            ...add("telegram"), tap("scan"), step("qr"), wait(200), shot("13-telegram-qr"), elsewhere, closeDialog(), check("given up", () => SignIn.step === "idle"),

            ...add("beeper"), shot("20-beeper"), check("not yet", () => !tour.find("send-code").enabled), type("someone@example.org"), enter(), step("input"), wait(200), shot("21-beeper-code"), steps(3, 1), type("123456"), step("done"), until(() => !tour.find("linked")),

            ...add("matrix"), shot("30-matrix"), over("the browser comes first", "matrix-browser", "matrix-user"), check("the usual server", () => count("homeserver-address") === 0), tap("homeserver"), wait(300), shot("31-matrix-server"),
            tap("homeserver-address"), ...instead("example.org"), tap("matrix-user"), type("nora"), tap("matrix-password"), type("anything"), shot("32-matrix-password"), enter(), until(() => SignIn.step === "done"), wait(100), shot("33-matrix-linked"), until(() => !tour.find("linked")),
            ...add("matrix"), tap("matrix-browser"), step("input"), wait(200), shot("34-matrix-asks"), check("nobody reads it", () => SignIn.secret && tour.find("answer").echoMode === TextInput.Password), type("anything"), enter(), step("done"), until(() => !tour.find("linked")),
            act("accounts"), wait(300), shot("40-accounts"), closeAll(),
        ];
    }

    // The same with a daemon where more goes wrong, and with WhatsApp for
    // Android on the same device.
    function signin() {
        const problem = words => check("why: " + words, () => shownIn("link-problem") === words);
        return [
            until(() => tour.find("welcome")), tap("welcome-whatsapp"), wait(250), shot("a0-with-android"), over("on this device before all others", "wa-android", narrow ? "phone-number" : "scan"),
            tap("wa-android"), wait(250), shot("a1-android"), type("34600000009"), enter(), step("code"), wait(150), shot("a2-android-code"), check("it is ready to be pasted", () => SignIn.copied),
            tap("android-type"), check("it is being typed", () => SignIn.typing), until(() => !SignIn.typing), until(() => SignIn.expired), wait(100), shot("a3-expired"), check("nothing to do with an old one", () => count("code-copy") + count("android-type") + count("android-open") === 0),
            tap("code-again"), step("code"), check("a new one", () => !SignIn.expired), tap("android-open"), until(() => tour.read(tour.option("ANDROID")).trim().split("\n").length === 2), check("what the helper was told", () => tour.read(tour.option("ANDROID")) === "root\ntype ABCD2345\nlaunch\n" || tour.read(tour.option("ANDROID")) === "type ABCD2345\nlaunch\n"),
            tap("dialog-back"), wait(200), check("where it was", () => tour.find("get-code") && !tour.find("scan")), tap("dialog-back"), wait(200),

            tap("phone-number"), ...instead("34600000000"), tap("get-code"), step("failed"), wait(200), problem(T.of("This number is not on WhatsApp")), shot("b0-refused"), tap("link-elsewhere"), wait(200),
            tap("scan"), step("qr"), step("failed"), wait(200), problem("Actualiza WhatsApp en el teléfono y vuelve a intentarlo"), shot("b1-old-app"), tap("link-again"), step("qr"), step("done"), wait(100), shot("b2-linked"),
            until(() => !tour.find("linked")), wait(300), check("no chats yet", () => Chats.state === "no-chats" && !tour.find("welcome")), shot("b3-no-chats"),

            ...add("telegram"), shot("c0-credentials"), tap("phone-number"), type("34600000002"), enter(), step("input"), type("00000"), until(() => SignIn.words.includes(T.of("That code is not right."))), wait(200), shot("c1-wrong-code"),
            type("12345"), check("after a mistake, only when it is sent", () => SignIn.step === "input"), tap("answer-send"), until(() => SignIn.secret), wait(200), shot("c2-password"), check("the third step", () => SignIn.at === 2),
            type("wrong"), enter(), until(() => SignIn.step === "input" && SignIn.words !== ""), wait(700), shot("c3-wrong-password"), type("the cat"), enter(), step("done"), until(() => !tour.find("linked")),
            ...add("telegram"), tap("phone-number"), type("34600000003"), enter(), step("input"), type("99999"), step("failed"), wait(200), shot("c4-too-many"), tap("link-elsewhere"), wait(250),
            // The daemon goes away in the middle of it, and is there again.
            tap("phone-number"), enter(), step("input"), type("77777"), step("failed"), wait(200), problem(T.of("Confluence is not running")), shot("c5-service-away"), until(() => Accounts.notice !== T.of("Background service not reachable")), wait(300), tap("link-again"), step("input"), wait(200), shot("c6-once-more"), closeDialog(),

            // What it needs is asked for as soon as it is there.
            ...add("beeper"), type("nora@example.org"), enter(), step("input"), type("123456"), step("done"), wait(100), shot("d0-beeper-linked"), until(() => tour.find("ask-cancel")), wait(300), shot("d1-recovery-key"), tap("ask-cancel"),

            ...add("matrix"), tap("homeserver"), wait(300), tap("homeserver-address"), ...instead("fail.example.org"), tap("matrix-browser"), step("failed"), wait(200), problem("No se encontró un servidor de Matrix con esa dirección: sin conexión"), shot("e0-no-server"), tap("link-elsewhere"), wait(300),
            check("the server is still there", () => tour.find("matrix-browser").enabled), tap("homeserver"), wait(300), tap("homeserver-address"), ...instead("matrix.org"), tap("matrix-browser"), step("browser"), wait(200), shot("e1-browser"),
            step("done"), until(() => !tour.find("linked")),
            ...add("matrix"), tap("matrix-user"), type("nora"), tap("matrix-password"), type("wrong"), tap("matrix-go"), step("failed"), wait(200), problem("El servidor rechazó el usuario o la contraseña"), shot("e2-rejected"), tap("link-elsewhere"), wait(200),
            check("no password is kept", () => tour.find("matrix-password").text === "" && tour.find("matrix-user").text === "nora"),
            // Escape is the way out, and nothing goes on behind it.
            [() => { root.said = []; }, 10], tap("matrix-browser"), step("browser"), key(Qt.Key_Escape), wait(300), check("closed, and given up", () => !tour.find("dialog-close") && SignIn.step === "idle" && asked("login_cancel") > 0), wait(3500), check("nobody was linked", () => count("linked") === 0),
        ];
    }

    // The window itself: its size, its keys, what is under the pointer, and
    // what it says when something goes wrong.
    function windowAgain() {
        return [
            until(() => count("chat-row") >= 6), check("the size it was left with", () => Ui.host.width === 780 && Ui.host.height === 640), shot("w9-as-it-was-left"),
        ];
    }
    function windowFirst() {
        const as = (width, wanted) => [[() => { tour.resize(width, 720); }, 500], check("the list at " + width, () => tour.find("chats").width === wanted), shot("w0-at-" + width)];
        const bar = () => tour.find("hover-bar"), at = (message, x) => [() => { tour.off(x ?? 0, 0); tour.hover("bubble", nthOf("bubble", message)); }, 300];
        const where = item => item.mapToItem(null, 0, 0);
        const marta = [() => { App.openChat("whatsapp-1", "marta"); }, 800];
        const again = [
            // What did not work is asked for once more by its note.
            ...leaveChat(), ...menuOfChat("general"), pick("Pin"), until(() => tour.find("toast-act")), check("it says why", () => saidUnreached("Could not change the chat") && shownIn("toast-act") === T.of("Try again")), wait(200), shot("w6-try-again"),
            [() => { root.said = []; }, 10], tap("toast-act"), until(() => root.said.length > 0), check("asked again, and refused again", () => asked("set_chat_pinned") === 2 && saidUnreached("Could not change the chat")), wait(5500), check("it goes by itself", () => !tour.find("toast-act")),
            // What is wrong with an account, by its name.
            marta, say("unlocked"), say("broken"), ...leaveChat(), until(() => Accounts.notice !== "" && Accounts.noticeLocked === ""), wait(300), shot("w7-an-account-fails"), check("whose it is", () => Accounts.notice.startsWith(T.fill("Problem with {}", "")) && !Accounts.notice.includes("Connection lost")),
        ];
        if (narrow)
            return [until(() => count("chat-row") >= 6), marta, wait(400), at("a"), check("there is no mouse", () => !bar()), tap("chat-back"), tap("main-menu"), check("nor keys", () => !entries().includes(T.of("Keyboard shortcuts"))), key(Qt.Key_Escape), marta, ...again];
        return [
            until(() => count("chat-row") >= 6), ...as(720, 300), ...as(1100, 352), marta, ...as(1500, 420), [() => { tour.resize(1100, 720); }, 500],

            // Beside the bubble under the pointer, on the side where there is room.
            at("a"), check("beside theirs", () => bar() && where(bar()).x > where(tour.find("bubble", nthOf("bubble", "a"))).x), shot("w1-hover-theirs"), check("small", () => bar().height === 32 && tour.find("hover-react").width === 28),
            at("b"), check("and mine", () => bar() && where(bar()).x + bar().width < where(tour.find("bubble", nthOf("bubble", "b"))).x), shot("w1b-hover-mine"),
            [() => { tour.hover("chat-menu"); }, 400], check("other buttons have it too", () => tour.find("chat-menu").hovered), at("b"), [() => { tour.hover("hover-reply"); }, 900], check("it waits for the pointer", () => bar()), check("and has a name", () => shownIn("tip") === T.of("Reply")), shot("w1c-over-it"), tap("hover-react"), wait(900), shot("w1d-reactions"), check("nothing lies over them", () => tour.find("hover-react").hovered && count("tip") === 0), check("only those", () => entries().length === 0 && count("reaction-pick") === 6 && bar()), tap("reaction-pick", 1), until(() => lastAsked("react")?.message === "b"), wait(200),
            at("a"), tap("hover-reply"), check("it is answered", () => Chat.reply.id === "a" && !bar() && tour.find("entry").activeFocus), shot("w2-reply"), key(Qt.Key_Escape), check("not any more", () => Chat.reply.id === undefined),
            at("a"), [() => { tour.hover("entry"); }, 300], check("gone with the pointer", () => !bar()),

            // Up, in an entry with nothing in it.
            tap("entry"), key(Qt.Key_Up), check("the last one of mine", () => Chat.bar.who === T.of("Editing") && tour.find("entry").text.startsWith("Muy bien")), shot("w3-edit-last"), key(Qt.Key_Up), check("it is being changed already", () => Chat.bar.who === T.of("Editing")), key(Qt.Key_Escape), check("left as it was", () => Chat.bar.who === undefined && tour.find("entry").text === ""),

            // From one chat to the next as the list has them.
            [() => { root.other = Chat.chat; }, 10], key(Qt.Key_Down, Qt.AltModifier), wait(500), check("the next", () => Chat.chat === listed()[listed().indexOf(root.other) + 1]), shot("w4-next"), key(Qt.Key_Up, Qt.AltModifier), wait(500), check("and back", () => Chat.chat === root.other),
            key(Qt.Key_F, Qt.ControlModifier), wait(300), check("to look for one", () => tour.find("search").checked), type("x"), shot("w4b-search"), type("yz"), wait(600), until(() => !Everywhere.looking), wait(200), shot("w4c-nothing-found"), check("nothing", () => count("not-found") === 1), key(Qt.Key_Escape),

            // The keys themselves.
            key(Qt.Key_Question, Qt.ControlModifier | Qt.ShiftModifier), wait(300), shot("w5-shortcuts"), check("all of them", () => count("shortcut") === 9), key(Qt.Key_Escape), wait(200), check("closed", () => !tour.find("shortcut")), tap("main-menu"), pick("Keyboard shortcuts"), check("from the menu too", () => count("shortcut") === 9), closeDialog(),
            ...again,

            // It is closed by the user and opened again. No window is larger
            // than the screen, which is not that large here.
            [() => { tour.resize(780, 640); tour.write(tour.option("AGAIN"), ""); }, 600],
        ];
    }

    // What moves: noted at each step of it, from `watch` to `watched`.
    property var watcher: null
    property var frames: []
    FrameAnimation { running: root.watcher !== null; onTriggered: { const one = root.watcher(); if (one) root.frames.push(one); } }
    function watch(watcher) { return still([() => { root.frames = []; root.watcher = watcher; }, 0]); }
    function watched(what, ok) {
        return [still([() => { root.watcher = null; }, 0]), check(what, () => {
            const good = ok(root.frames);
            if (!good)
                console.warn("[tour] frames:", JSON.stringify(root.frames));
            return good;
        })];
    }
    readonly property bool moving: tour.option("MOTION") !== "off"
    // Done once, a moment after the next message came or somebody began to write:
    // while the list is on its way to the end.
    property var soon: null
    Connections {
        target: Chat
        function onArrived() { if (root.soon) shortly.restart(); }
        function onHeaderChanged() { if (root.soon && Chat.written) shortly.restart(); }
    }
    Timer { id: shortly; interval: 50; onTriggered: { const what = root.soon; root.soon = null; what(); } }
    // It only goes one way, and gets there.
    function oneWay(values, to) {
        const way = Math.sign(to - values[0]);
        return values.every((value, i) => i === 0 || (value - values[i - 1]) * way >= -0.01) && Math.abs(values[values.length - 1] - to) < 0.01;
    }
    // Something was seen between where it began and where it ended, or it was not
    // when nothing is to move. The first that is seen may be late, and a size has
    // little left to go by then.
    function passed(values) {
        const first = values[0], last = values[values.length - 1], least = Math.max(0.001, Math.min(0.02, Math.abs(last - first) / 10));
        return values.some(value => Math.abs(value - first) > least && Math.abs(value - last) > least) === moving;
    }
    // What the program took of a processor so far, in seconds.
    function spent() {
        const told = tour.read("/proc/self/stat"), parts = told.slice(told.lastIndexOf(")") + 2).split(" ");
        return (Number(parts[11]) + Number(parts[12])) / 100;
    }
    // With nothing in sight that plays or moves it has nothing to do: the cursor
    // of the text blinks, and that is all.
    function idle(what) {
        let before = 0;
        return [[() => { tour.blink(true); }, 3000], [() => { before = spent(); }, 10000], check("it rests with " + what, () => {
            const took = spent() - before;
            console.log("[tour] with", what, "it took", took.toFixed(2), "s of a processor in ten, of", spent().toFixed(2), "so far");
            tour.blink(false);
            return took <= 0.1;
        })];
    }

    // What is sent and what arrives, at each step of its way, and what the program
    // does once all of it is there.
    function movements() {
        const list = () => tour.find("messages"), end = () => list().fromEnd;
        const said = text => { for (let row = 0; row < every.count; ++row) if (every.objectAt(row).body === text) return row; return -1; };
        // Where the bubble that says it is on screen, and how much is there of it.
        const at = text => {
            const row = list().itemAtIndex(said(text)), bubble = row?.bubble;
            return bubble ? { y: row.y + row.height - list().contentY, w: bubble.width, h: bubble.height, o: bubble.opacity, s: bubble.scale } : null;
        };
        const all = (frames, text, what) => frames.map(frame => frame[text]?.[what]).filter(value => value !== undefined);
        // It comes in once, from nothing.
        const comes = (frames, text) => {
            const seen = all(frames, text, "o"), sizes = all(frames, text, "s");
            return oneWay(seen, 1) && passed(seen) && oneWay(sizes, 1) && passed(sizes);
        };
        // Everything stands where it stood after the first of them came to rest.
        const rests = (frames, text) => {
            const from = frames.findIndex(frame => frame[text]?.o === 1 && Math.abs(frame.end) < 0.01);
            return from >= 0 && ["y", "w", "h"].every(what => new Set(all(frames.slice(from), text, what)).size === 1);
        };
        const quick = ["uno", "dos", "tres", "cuatro", "cinco"];
        let last = "", before = 0, kept = null, place = 0, far = "";
        const seen = id => {
            const row = rowOf(id), item = list().itemAtIndex(row), y = item ? item.y - list().contentY : -1;
            return item && y > -item.height && y < list().height;
        };
        // Somebody asks for a message that is far away while something else makes
        // the list go to its end.
        const elsewhere = (what, ...makes) => [
            [() => { far = every.objectAt(Math.floor(every.count / 2)).message; place = 0; root.soon = () => { place = Math.abs(end()); Chat.reach(far); }; }, 10], ...makes, until(() => root.soon === null), wait(900),
            check("it was on its way, with " + what, () => place > 0.5 === moving), check("and stays at the message, with " + what, () => !list().stuck && end() > 80 && seen(far)),
        ];
        return [
            ...linkDemo(), wait(600), [() => { App.openChat("demo-1", "wa-marta"); }, 700], until(() => count("bubble") > 3), wait(400), shot("01-chat"),

            // A message of the user: one row from the first moment, and its tick
            // takes the place of the clock.
            [() => { last = newest().body; before = every.count; }, 10], watch(() => said("¿Vienes?") < 0 ? null : { mine: at("¿Vienes?"), last: at(last), end: end() }),
            tap("entry"), type("¿Vienes?"), enter(), until(() => ["sent", "delivered", "read"].includes(every.objectAt(said("¿Vienes?"))?.status)), wait(150),
            ...watched("it comes in once", frames => comes(frames, "mine")),
            check("the ones above make room", () => oneWay(all(frames, "last", "y"), at(last).y) && passed(all(frames, "last", "y")) && passed(frames.map(frame => frame.end))),
            check("the tick moves nothing", () => rests(frames, "mine")), check("one row", () => every.count === before + 1 && rows("¿Vienes?") === 1), shot("02-sent"),

            // The other side writes, and says it.
            watch(() => ({ mine: at("¿Vienes?"), writes: count("writing"), end: end() })), until(() => count("writing") === 1), wait(300), check("the end is in sight", () => Math.abs(end()) < 0.01), shot("03-writes"),
            ...watched("the list makes room", frames => oneWay(all(frames, "mine", "y"), at("¿Vienes?").y) && passed(all(frames, "mine", "y"))),
            watch(() => ({ theirs: at("You said: ¿Vienes?"), mine: at("¿Vienes?"), end: end() })), until(() => said("You said: ¿Vienes?") === 0), wait(400),
            ...watched("the answer comes in once", frames => comes(frames, "theirs") && oneWay(all(frames, "mine", "y"), at("¿Vienes?").y)), check("nobody writes any more", () => count("writing") === 0), shot("04-answered"),

            // Several, one right after another.
            [() => { before = every.count; }, 10], watch(() => { const frame = {}; quick.forEach(text => { frame[text] = at(text); }); return frame; }),
            ...quick.map(text => [() => { Chat.sendText(text); }, 90]), until(() => quick.every(text => ["sent", "delivered", "read"].includes(every.objectAt(said(text))?.status))),
            ...watched("each comes in once", frames => quick.every(text => comes(frames, text))), check("a row for each", () => quick.every(text => rows(text) === 1)), shot("05-five"),
            until(() => newest().body.startsWith("You said") && count("writing") === 0), wait(3000),

            // Far from the end nothing moves, but the number on the way back. The
            // finger rests before it goes: the list has no speed then.
            [() => { Chat.sendText("luego"); }, 200], [() => { tour.pull("messages", 0, 260); }, 500], lift(), wait(700), check("away from the end", () => !list().stuck && end() > 80),
            [() => { kept = list().itemAt(100, list().contentY + list().height / 2); place = kept.mapToItem(null, 0, 0).y; }, 10], until(() => count("writing") === 1), until(() => tour.find("to-end-count")), wait(300),
            check("what is read stays there", () => kept.mapToItem(null, 0, 0).y === place && list().missed > 0), shot("06-away"),
            watch(() => ({ end: end() })), tap("to-end"), wait(200), ...watched("the way back", frames => oneWay(frames.map(frame => frame.end), 0) && passed(frames.map(frame => frame.end))), shot("07-back"),

            // The user has the last word on where it goes.
            [() => { tour.pull("messages", 0, 300); }, 260], lift(), wait(900), [() => { tour.tap("to-end"); }, 40], [() => { tour.pull("messages", 0, 200); }, 260], lift(), wait(900), check("a finger stops it", () => !list().stuck && end() > 80), tap("to-end"), wait(300),
            check("and it goes there again", () => Math.abs(end()) < 0.01),
            until(() => count("writing") === 0), wait(300), ...elsewhere("one that is sent", [() => { Chat.sendText("de paso"); }, 10]), until(() => Chat.written), wait(300), shot("07b-elsewhere"), tap("to-end"), wait(300),
            [() => { Chat.sendText("otra vez"); }, 300], ...elsewhere("somebody who writes"), until(() => count("writing") === 0), wait(300), tap("to-end"), wait(300),

            tap("entry"), ...idle("a conversation"), tap("send"), until(() => Recorder.active), wait(1500), shot("08-records"), tap("record-discard"), until(() => !Recorder.active), ...idle("the recorder closed"),
        ];
    }

    // The stickers that play, the viewer, a sticker that is held and a call that
    // rings, at each step of their way.
    function playing() {
        const list = () => tour.find("messages"), black = () => tour.find("viewer-black");
        const field = what => frames.map(frame => frame[what]).filter(value => value !== undefined);
        // The stickers of the conversation from the lowest one up, whether each
        // plays, and whether its middle is in sight.
        const stickers = () => {
            const out = [], top = list().mapToItem(null, 0, 0).y;
            for (let nth = count("sticker-picture"); nth > 0; --nth) {
                const picture = tour.find("sticker-picture", nth - 1), middle = picture.mapToItem(null, 0, picture.height / 2).y - top;
                out.push({ plays: picture.moves, seen: middle >= 0 && middle <= list().height });
            }
            return out;
        };
        // The three lowest of those in sight, and no others.
        const right = () => {
            let left = moving ? 3 : 0;
            return stickers().every(one => one.plays === (one.seen && left > 0 && left-- > 0)) && count("moving-picture") === (moving ? Math.min(3, stickers().filter(one => one.seen).length) : 0);
        };
        const zoomed = () => page().zoom;
        const sheet = () => tour.find("viewer-picture"), ring = nth => tour.find("call-ring", nth ?? 0);
        let place = null, pictures = 0;
        const quick = () => {
            for (let nth = count("moving-picture"); nth > 0; --nth)
                if (String(tour.find("moving-picture", nth - 1).path).endsWith("quick.webp"))
                    return tour.find("moving-picture", nth - 1);
            return null;
        };
        return [
            until(() => count("chat-row") >= 6), [() => { Theme.set("media_motion", moving ? "always" : undefined); App.openChat("whatsapp-1", "marta"); }, 700], until(() => count("bubble") > 0),
            ...Array.from({ length: 6 }, () => [() => { Chat.sendSticker("moving"); }, 250]), wait(900),
            check("as many as may", () => stickers().filter(one => one.seen).length >= 4 && right()), shot("01-stickers"),
            [() => { tour.pull("messages", 0, 330); }, 500], lift(), wait(2200), check("others, further up", () => right()), shot("02-further-up"),
            [() => { Theme.set("media_motion", "never"); }, 300], check("none of them", () => count("moving-picture") + count("play-mark") === 0), shot("03-never"),
            [() => { Theme.set("media_motion", "tap"); }, 300], check("each waits for its own tap", () => count("moving-picture") === 0 && count("play-mark") === stickers().length), tap("play-mark", 1), check("that one", () => count("moving-picture") === 1), shot("04-tapped"),
            until(() => count("moving-picture") === 0), [() => { Theme.set("media_motion", "always"); }, 400], check("always is also without the rest", () => count("moving-picture") === 3), [() => { Theme.set("media_motion", moving ? "always" : undefined); }, 300],
            tap("to-end"), wait(400), check("at the end again", () => right()),

            // However large and fast one is, it is shown small and thirty times a
            // second.
            say("quick"), until(() => tour.find("sticker-picture", count("sticker-picture") - 1).path.endsWith("quick.webp")), wait(900), check("it plays with the others", () => right()),
            ...(moving ? [until(() => quick()?.drawn), watch(() => { const one = quick(); return one && { shot: one.shot, side: Math.max(one.frame.width, one.frame.height) }; }), [() => { pictures = 0; quick().shotChanged.connect(() => { ++pictures; }); }, 2000],
                ...watched("as small as it is seen", () => field("side").every(side => side === 192)), check("thirty a second", () => pictures > 40 && pictures <= 64)] : []),

            // What is pressed goes down, and the place for a finger does not.
            [() => { place = tour.find("send").mapToItem(null, 0, 0); tour.press("stickers"); }, 200], check("a round button", () => tour.find("stickers").drawn === (moving ? 0.92 : 1) && tour.find("send").mapToItem(null, 0, 0).x === place.x), [() => { tour.cancel(); }, 300],
            check("and comes back", () => tour.find("stickers").drawn === 1),

            // Held, one grows out of the panel.
            tap("stickers"), until(() => tour.find("sticker-cell")), wait(400), shot("05-panel"),
            [() => { tour.press("sticker-cell"); }, 200], check("pressed", () => tour.find("sticker-cell").drawn === (moving ? 0.92 : 1)),
            watch(() => { const page = tour.find("sticker-preview"); return page ? { wide: page.mapToItem(null, page.width, 0).x - page.mapToItem(null, 0, 0).x, low: page.mapToItem(null, 0, page.height).y } : null; }),
            until(() => tour.find("sticker-preview")), wait(400), [() => { tour.release(); }, 250],
            ...watched("it grows from its lower edge", () => frames.length > 3 && (frames[0].wide < 200) === moving && Math.max(...field("low")) - Math.min(...field("low")) < 24), check("it plays, wherever the others are", () => tour.find("sticker-preview").width === 268 && count("moving-picture") >= 1), shot("06-held"),
            key(Qt.Key_Escape), tap("stickers"), wait(300),

            // A call rings.
            say("call"), until(() => Calls.phase === "ringing"), watch(() => ring() ? { one: ring(0).scale, other: ring(1).scale, seen: ring(0).opacity } : null), wait(1700),
            ...watched("the rings breathe, one after the other", () => moving ? Math.max(...field("one")) > 1.07 && Math.min(...field("seen")) < 0.4 && frames.some(frame => Math.abs(frame.one - frame.other) > 0.01) : frames.every(frame => frame.one === 1 && frame.other === 1 && frame.seen === 1)), shot("07-rings"),
            tap("call-accept"), until(() => Calls.phase === "going"), wait(300), check("no more", () => ring(0).scale === 1 && ring(1).scale === 1 && ring(0).opacity === 1 && ring(1).opacity === 1), shot("08-in-call"), tap("call-hangup"), until(() => Calls.phase === ""),

            // The viewer: it comes up, a picture is made larger, dragged down and
            // let go too early, and then not.
            [() => { App.openChat("whatsapp-1", "files"); }, 800], ...goTo("image-here"),
            watch(() => black() ? { seen: tour.find("viewer").opacity, size: tour.find("viewer-pages").scale } : null), [() => { tour.tap("media-tile", nthOf("media-tile", "image-here")); }, 500],
            ...watched("it comes up", () => oneWay(field("seen"), 1) && passed(field("seen")) && oneWay(field("size"), 1) && passed(field("size"))), check("the picture", () => viewing("image-here")), shot("09-viewer"),
            watch(() => sheet() ? { wide: sheet().width, off: sheet().x } : null), [() => { tour.off(60, 40); tour.press("viewer-pages"); tour.release(); tour.off(60, 40); tour.press("viewer-pages"); tour.release(); }, 500],
            ...watched("larger, by steps", () => oneWay(field("wide"), sheet().width) && passed(field("wide")) && oneWay(field("off"), sheet().x)), check("larger", () => zoomed() > 1.5), shot("10-larger"),
            [() => { tour.tapTwice("viewer-pages"); }, 500], check("and back", () => zoomed() === 1 && sheet().width === page().whole.width),
            [() => { tour.pull("viewer-pages", 0, 60); }, 260], check("it follows the finger", () => page().fallen > 40 && Math.abs(sheet().mapToItem(null, 0, 0).y - (page().height - sheet().height) / 2 - page().fallen) < 0.01 && black().opacity < 1 && !tour.find("viewer-close")), shot("11-dragged"),
            watch(() => ({ fallen: page().fallen })), lift(), ...watched("back to its place", () => oneWay(field("fallen"), 0) && passed(field("fallen"))), check("it stays, with its bars", () => viewing("image-here") && black().opacity === 1 && tour.find("viewer-close")), shot("12-let-go"),
            [() => { tour.pull("viewer-pages", 0, -120); }, 260], check("up it goes nowhere", () => page().fallen === 0), lift(), check("there", () => viewing("image-here")),
            [() => { tour.pull("viewer-pages", 10, 140); }, 260], lift(), check("dragged away", () => !tour.find("viewer-pages")), shot("13-closed"),

            // The picture comes in over what stood for it.
            [() => { Chat.sendText("clean"); }, 500], until(() => viewOf("image-remote") !== "here"), ...goTo("image-remote"), wait(300), watch(() => { const picture = tour.find("media-picture", nthOf("media-picture", "image-remote")); return picture ? { seen: picture.seen } : null; }),
            [() => { Chat.fetch("image-remote"); }, 100], until(() => viewOf("image-remote") === "here"), wait(400), ...watched("the picture after its preview", () => field("seen")[field("seen").length - 1] === 1 && field("seen").some(value => value < 0.9) === moving), shot("14-came"),
        ];
    }

    function run(list) { steps = steps.concat(list); }
    Component.onCompleted: {
        const scene = tour.option("SCENE");
        // There, the one it was left with is looked at.
        if (scene !== "window" || tour.option("ROUND") !== "2")
            tour.resize(parseInt(tour.option("WIDTH")), parseInt(tour.option("HEIGHT")));
        const motion = tour.option("MOTION");
        run([check("the motion asked for", () => !motion || Motion.choice === motion && Motion.on === (motion === "on")), scheme(tour.option("SCHEME") || "dark")]);
        run(scene === "attachments" ? attachments() : scene === "demo" ? demo() : scene === "calls" ? calls() : scene === "camera" ? camera() : scene === "leave" ? leave() : scene === "looks" ? looks() : scene === "media" ? media() : scene === "voice" ? voice() : scene === "messages" ? messages() : scene === "writing" ? writing() : scene === "stickers" ? stickers() : scene === "conversation" ? conversation() : scene === "states" ? states() : scene === "details" ? details() : scene === "photos" ? photos() : scene === "bubbles" ? bubbles() : scene === "groups" ? groups() : scene === "sends" ? sends() : scene === "older" ? older() : scene === "replaced" ? replaced() : scene === "tabs" ? tabs() : scene === "rows" ? list() : scene === "absent" ? absent() : scene === "settings" ? settings() : scene === "limited" ? limited() : scene === "linking" ? linking() : scene === "signin" ? signin() : scene === "window" ? (tour.option("ROUND") === "2" ? windowAgain() : windowFirst()) : scene === "trouble" ? trouble() : scene === "motion" ? movements() : scene === "playing" ? playing() : full());
        run([[() => { tour.finish(0); }, 100]]);
        goOn.start();
    }
    Timer {
        id: moment
        property string name
        interval: 100
        onTriggered: {
            root.note(name + "-early");
            tour.shot(name + "-early");
        }
    }
    Timer {
        id: goOn
        interval: 300
        onTriggered: {
            if (root.at >= root.steps.length)
                return;
            const step = root.steps[root.at];
            let done;
            try {
                done = step[0]();
            } catch (error) {
                console.warn("[tour] step", root.at, "failed:", error, error.stack);
                tour.finish(1);
                return;
            }
            if (done === false) {
                if (++root.tries > 60) {
                    console.warn("[tour] step", root.at, "never came true:", step[0]);
                    tour.shot("failed");
                    tour.finish(1);
                    return;
                }
                interval = 200;
            } else {
                root.tries = 0;
                interval = step[1];
                moment.name = !root.twice || step.still || step.picture ? "" : root.next(root.at);
                if (moment.name !== "") {
                    moment.start();
                    interval = Math.max(interval, moment.interval + 30);
                }
                ++root.at;
            }
            start();
        }
    }
}
