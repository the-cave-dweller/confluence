// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
import QtQuick
import QtQuick.Templates as Base
import Confluence

// The conversation: its header, the messages and the composer.
Item {
    id: page
    property bool canGoBack: false
    readonly property int most: 860
    // What is in the place of the messages: `search`, `media`, `details` or
    // nothing.
    property string over
    // What is under that, to go back to: the media are opened from the page
    // about the chat, too.
    property string under
    // Where that page goes. `Aside` puts it there.
    readonly property alias place: place
    // Where short notes about the conversation go: over its messages.
    readonly property Item ground: over === "details" ? place : covering.item ?? view
    signal back()
    // The user wants to see who is in it.
    signal aboutWanted()

    FontMetrics { id: letters; font.family: Qt.application.font.family; font.pixelSize: Theme.fontSize; font.weight: Font.DemiBold }
    FontMetrics { id: smallLetters; font.family: Qt.application.font.family; font.pixelSize: Theme.small }

    function search() {
        if (!Chat.searchable || !Chat.open)
            return;
        if (over === "search") {
            field.forceActiveFocus();
            return;
        }
        cover("search");
        field.forceActiveFocus();
    }
    function cover(what) {
        composer.rest();
        under = over === "details" ? over : "";
        over = what;
    }
    function uncover() {
        if (over === "search")
            Found.query = "";
        under = "";
        over = "";
    }
    // Something over the conversation, or the panel under it, is left before
    // the conversation is.
    readonly property bool goesBack: over !== "" || composer.panelShown
    function stepBack() {
        if (over === "")
            composer.leavePanel();
        else if (under !== "")
            cover(under);
        else
            uncover();
    }
    // The entries of the menu of the conversation, by their names. What mutes
    // it is as in the menu of its row.
    function entry(name) {
        switch (name) {
        case "search":
            return { text: T.of("Search in this chat"), icon: "search", run: () => page.search() };
        case "media":
            return { text: T.of("Media"), icon: "pictures", run: () => page.cover("media") };
        case "keep-media":
            return { text: T.of("Keep the media of this conversation"), icon: "star", checked: Chat.keepMedia, run: () => Chat.setKeepMedia(!Chat.keepMedia) };
        case "details":
            return { text: T.of("Details"), icon: "info", run: () => page.aboutWanted() };
        case "appearance":
            return { text: T.of("Appearance"), icon: "brush", run: () => App.act("appearance") };
        }
        return ChatMenu.entriesOf(Chat.account, Chat.chat).find(row => row.name === name);
    }
    Connections {
        target: Chat
        function onOpened() { page.uncover(); }
        function onClosed() { page.uncover(); }
        // A message is to be shown.
        function onHuntingChanged() { if (Chat.hunting) page.uncover(); }
    }

    Rectangle {
        anchors.fill: parent
        visible: Chat.open
        color: Theme.background
    }
    ChatGround {
        anchors { top: header.bottom; left: parent.left; right: parent.right; bottom: parent.bottom }
        visible: Chat.open
    }

    Rectangle {
        id: header
        width: parent.width
        height: 56
        visible: Chat.open
        color: Theme.window
        z: 1
        IconButton {
            id: leave
            objectName: "chat-back"
            visible: page.canGoBack || page.over !== ""
            x: 4
            anchors.verticalCenter: parent.verticalCenter
            name: "back"
            text: T.of("Back")
            onClicked: page.goesBack ? page.stepBack() : page.back()
        }
        SearchField {
            id: field
            objectName: "chat-search"
            visible: page.over === "search"
            anchors { left: leave.right; leftMargin: 4; right: parent.right; rightMargin: 8; verticalCenter: parent.verticalCenter }
            hint: T.of("Search in this chat")
            onTextChanged: Found.query = text
            Connections { target: page; function onOverChanged() { if (page.over !== "search") field.clear(); } }
        }
        Column {
            visible: page.over === "media" || page.over === "details"
            anchors { left: leave.right; leftMargin: 6; right: parent.right; rightMargin: 12; verticalCenter: parent.verticalCenter }
            Txt { width: parent.width; text: page.over === "details" ? T.of("Details") : T.of("Media"); font.weight: Font.DemiBold; wrapMode: Text.NoWrap; elide: Text.ElideRight }
            // The page about the chat says its name by itself.
            Txt { visible: page.over === "media"; width: parent.width; text: Chat.name; color: Theme.dim; font.pixelSize: Theme.small; wrapMode: Text.NoWrap; elide: Text.ElideRight }
        }
        // Who it is with. It opens the page about them, where there is one.
        Base.AbstractButton {
            id: about
            objectName: "chat-about"
            visible: page.over === ""
            anchors { left: parent.left; leftMargin: page.canGoBack ? 44 : 8; right: buttons.left; rightMargin: 2; verticalCenter: parent.verticalCenter }
            height: 48
            enabled: ChatInfo.offered
            text: Chat.name
            Accessible.name: Chat.detail ? Chat.name + ", " + Chat.detail : Chat.name
            Accessible.description: T.of("Details")
            onClicked: page.aboutWanted()
            background: Rectangle {
                radius: 12
                color: about.pressed ? Theme.press : about.hovered ? Theme.hover : "transparent"
                border.width: about.visualFocus ? 2 : 0
                border.color: Theme.accentText
            }
            contentItem: Item {
                Avatar {
                    id: face
                    x: 6
                    anchors.verticalCenter: parent.verticalCenter
                    size: 36
                    name: Chat.name
                    path: Chat.avatar
                }
                Column {
                    anchors { left: face.right; leftMargin: 12; right: parent.right; rightMargin: 6; verticalCenter: parent.verticalCenter }
                    // Both are as high as their letters, whatever is written: nothing
                    // moves when the lower one says something else.
                    Txt {
                        objectName: "chat-name"
                        width: parent.width
                        height: Math.ceil(letters.height)
                        text: Chat.name
                        font.weight: Font.DemiBold
                        wrapMode: Text.NoWrap
                        elide: Text.ElideRight
                    }
                    Txt {
                        objectName: "chat-detail"
                        width: parent.width
                        height: Math.ceil(smallLetters.height)
                        text: Chat.detail
                        color: Chat.detailTone === "lively" ? Theme.accentText : Chat.detailTone === "trouble" ? Theme.warning : Theme.dim
                        font.pixelSize: Theme.small
                        wrapMode: Text.NoWrap
                        elide: Text.ElideRight
                    }
                }
            }
        }
        Row {
            id: buttons
            visible: page.over === ""
            anchors { right: parent.right; rightMargin: 6; verticalCenter: parent.verticalCenter }
            IconButton { visible: Chat.calls; objectName: "call-video"; name: "camera"; text: T.of("Video call"); onClicked: Chat.call(true) }
            IconButton { visible: Chat.calls; objectName: "call-voice"; name: "phone"; text: T.of("Voice call"); onClicked: Chat.call(false) }
            IconButton {
                id: more
                objectName: "chat-menu"
                name: "more"
                text: T.of("Menu")
                onClicked: Ui.menu(more, ChatActs.ofOpen(Chat.account, Chat.chat).map(name => page.entry(name)))
            }
        }
        Rectangle { anchors.bottom: parent.bottom; width: parent.width; height: 1; color: Theme.line }
    }

    ListView {
        id: view
        objectName: "messages"
        // At the end: what arrives keeps the end in sight.
        property bool stuck: true
        readonly property real fromEnd: -(contentY + height) + (originY + contentHeight)
        // Nearer than this it counts as being there.
        readonly property int near: 80
        // The message that was asked for.
        property string sought
        // Those that came while the end was out of sight.
        property int missed: 0
        onStuckChanged: if (stuck) missed = 0
        // The row where the new ones begin, while the page still takes its form
        // around it.
        property int fresh: -1
        // The user has not moved it since the conversation was opened.
        property bool untouched: true
        function toEnd() {
            rest();
            fresh = -1;
            stuck = true;
            positionViewAtBeginning();
        }
        function stay() {
            if (glide.running)
                return;
            if (fresh >= 0)
                toNews();
            else if (stuck)
                positionViewAtBeginning();
        }
        // The same as `toEnd`, and it is seen how it gets there. From far away
        // only the last page of the way is.
        function glideToEnd() {
            const far = fromEnd;
            fresh = -1;
            untouched = false;
            stuck = true;
            glideBy(far);
        }
        // On its way to the end: how far from it. The end is looked up at each
        // step, as rows that still take their form move it.
        property real behind: 0
        function glideBy(far) {
            glide.stop();
            behind = Math.max(-height, Math.min(height, far));
            glide.start();
        }
        function rest() {
            glide.stop();
            behind = 0;
        }
        onBehindChanged: if (glide.running || behind !== 0) contentY = originY + contentHeight - height - behind
        // The end is this much further away than it was: what is on screen goes
        // there from where it is.
        function drift(more) {
            if (!stuck || moved || more === 0)
                return;
            if (Motion.on)
                glideBy(behind + more);
            else
                view.toEnd();
        }
        // The last message before others come after it, and where it began.
        property Item last: null
        property real lastTop: 0
        function goToNews(row) {
            rest();
            fresh = row;
            toNews();
            // Their heights are only guessed at before they were on screen.
            Qt.callLater(view.toNews);
            opening.restart();
        }
        // Where the messages begin that were not read yet: a little under the
        // top, unless there is less than that before or after them. A few that
        // leave room are at the end, as always.
        function toNews() {
            if (fresh < 0 || fresh >= count)
                return;
            forceLayout();
            // This makes the row, and stops at the ends of the list: where the
            // row is says how far to go.
            positionViewAtIndex(fresh, ListView.End);
            contentY = Math.min(Math.max(originY, (itemAtIndex(fresh)?.y ?? contentY) - near), originY + contentHeight - height);
            // So little is left then that they are still in sight at the end.
            stuck = fromEnd < near;
            if (stuck)
                positionViewAtBeginning();
        }
        // The message in the middle stays where it is when one under it gets
        // another height: a part that joins its album late, or what an edit
        // makes longer. Its lower edge, now and when it was last looked at.
        property Item kept: null
        property real keptAt: 0
        property bool settling: false
        readonly property real keptEdge: kept ? kept.y + kept.height : 0
        function keep() {
            kept = itemAt(width / 2, contentY + height / 2);
            keptAt = keptEdge;
        }
        function settle() {
            const by = kept && !stuck && !moving ? keptEdge - keptAt : 0;
            if (by !== 0)
                contentY = Math.max(originY, Math.min(contentY + by, originY + contentHeight - height));
            settling = false;
            keep();
        }
        onKeptEdgeChanged: {
            settling = true;
            Qt.callLater(view.settle);
        }
        // Brings a message to the middle. Those on the way are only guessed at
        // until they were on screen, so it looks again.
        function goTo(row) {
            positionViewAtIndex(row, ListView.Center);
            Qt.callLater(() => {
                positionViewAtIndex(row, ListView.Center);
                stuck = fromEnd < near;
            });
        }
        // `asked`: by the user, scrolling. That counts while others load, too.
        function wantOlder(asked) {
            if (Chat.open && Chat.more && (asked || !Chat.loading) && contentY - originY < 400)
                Chat.loadOlder(asked);
        }

        visible: Chat.open
        enabled: page.over === ""
        anchors { top: header.bottom; left: parent.left; right: parent.right; bottom: composer.top }
        // Out of the way of the menu of a message.
        transform: Translate {
            y: -Ui.lift
            Behavior on y { NumberAnimation { duration: Motion.normal; easing.type: Easing.OutCubic } }
        }
        model: Chat
        // The first of the model is the newest, at the bottom.
        verticalLayoutDirection: ListView.BottomToTop
        // Upside down: the header is the space under the newest. Each message
        // has some above it.
        header: Item {
            id: foot
            width: view.width
            height: 8 + (writer.active ? writer.height + 8 : 0)
            property real before: 8
            onHeightChanged: {
                const more = height - before;
                before = height;
                view.drift(more);
            }
            // Somebody who is writing, where that will be.
            Loader {
                id: writer
                active: Chat.written
                x: Math.max(8, (view.width - page.most) / 2) + (Chat.faces ? 32 + 6 : 0)
                y: 8
                transform: Translate { id: up }
                transformOrigin: Item.BottomLeft
                sourceComponent: Writing { objectName: "writing" }
                onLoaded: comes.run()
                Arrival { id: comes; target: writer; by: up }
            }
        }
        // Where the chat begins, once that is reached.
        footer: Item {
            width: view.width
            height: Chat.begins ? beginning.height + 14 : 2
            Rectangle {
                id: beginning
                visible: Chat.begins
                anchors { horizontalCenter: parent.horizontalCenter; bottom: parent.bottom; bottomMargin: 4 }
                width: begins.width + 22
                height: begins.height + 8
                radius: Math.min(12, height / 2)
                // A picture behind it could be of any colour, and no line of a
                // pattern is to run through the words.
                readonly property bool covers: Theme.wallpaper !== "" || Theme.tile !== ""
                color: covers ? Theme.plate : "transparent"
                Txt {
                    id: begins
                    objectName: "chat-begins"
                    anchors.centerIn: parent
                    width: Math.min(Math.ceil(implicitWidth), view.width - 48)
                    text: T.of("This is where the chat begins")
                    color: beginning.covers ? Theme.onPlate : Qt.alpha(Theme.onBackground, 0.68)
                    font.pixelSize: Theme.small
                    horizontalAlignment: Text.AlignHCenter
                }
            }
        }
        clip: true
        boundsBehavior: Flickable.StopAtBounds
        cacheBuffer: 600
        Base.ScrollBar.vertical: Bar { id: bar; objectName: "messages-bar" }
        delegate: MessageRow {
            width: view.width
            most: page.most
            sought: view.sought === message
            by: view.pulled === message ? view.by : 0
        }
        // By the user, with a finger or the bar.
        readonly property bool moved: moving || bar.pressed
        onMovedChanged: {
            if (moved) {
                rest();
                fresh = -1;
                untouched = false;
            } else {
                stuck = fromEnd < near;
            }
        }
        onContentYChanged: {
            if (moved)
                stuck = fromEnd < near;
            if (!settling)
                keep();
            wantOlder(moved);
            look();
            // Only when it is the user who goes elsewhere.
            if (moved && !stuck)
                day.tell();
        }
        onCountChanged: {
            if (opens && count > 0) {
                opens = false;
                together.run();
            }
            Qt.callLater(view.stay);
            look();
        }
        onContentHeightChanged: {
            if (!moved)
                Qt.callLater(view.stay);
            look();
        }
        onHeightChanged: {
            Qt.callLater(view.stay);
            look();
        }
        NumberAnimation {
            id: glide
            target: view
            property: "behind"
            to: 0
            duration: Motion.normal
            easing.type: Easing.OutCubic
            onFinished: view.toEnd()
        }
        // The messages of a conversation that is opened come in all together.
        property bool opens: false
        Fade { id: together; target: view }
        // What the links on screen lead to, once the list rests: nothing is
        // asked of those that only pass by, nor while something covers them.
        readonly property bool looks: Chat.previews && page.over === "" && App.visible && App.chatShown && !(Ui.host?.covered ?? false)
        onLooksChanged: look()
        function look() {
            if (looks)
                resting.restart();
        }
        Timer {
            id: resting
            interval: 250
            onTriggered: {
                if (!view.looks)
                    return;
                const ids = [];
                for (let y = view.contentY; y < view.contentY + view.height;) {
                    const row = view.itemAt(view.width / 2, y);
                    if (row)
                        ids.push(row.message);
                    y = row ? Math.max(y + 1, row.y + row.height) : y + 8;
                }
                Chat.seen(ids);
            }
        }
        // Told when all of it is in its place: what is said then can move it.
        readonly property bool nearStart: contentY - originY < 200 || contentHeight <= height
        onNearStartChanged: Qt.callLater(tellStart)
        Component.onCompleted: tellStart()
        function tellStart() { Chat.nearStart = nearStart; }

        // The day of the message at the top, unless that is in sight as it is.
        // `room`: what is taken up there by what says so.
        function dayOnTop(room) {
            const at = indexAt(width / 2, contentY + room), row = itemAtIndex(at);
            return !row || (row.dayLine >= 0 && row.y + row.dayLine > contentY) ? "" : Chat.dayAt(at);
        }

        // A message is answered by pulling its bubble to the right: the one
        // that is pulled, how far it is, and where the finger goes, which is
        // decided once.
        property string pulled
        property real by: 0
        property int aim: Swipe.Unclear
        interactive: !pulling.active
        // The row at a point of the window, if its message can be answered.
        function answerable(point) {
            const at = contentItem.mapFromItem(null, point), row = itemAt(at.x, at.y);
            return row?.answers && !row.joined ? row : null;
        }
        // Where the finger is on the window: what is under it may move along.
        function follow(point) {
            const dx = point.scenePosition.x - point.scenePressPosition.x, dy = point.scenePosition.y - point.scenePressPosition.y;
            if (aim === Swipe.Unclear) {
                aim = Swipe.aim(dx, dy);
                if (aim !== Swipe.Pulls)
                    return;
                const row = point.scenePressPosition.x < Swipe.edge ? null : answerable(point.scenePressPosition);
                if (!row) {
                    aim = Swipe.Elsewhere;
                    return;
                }
                back.stop();
                pulled = row.message;
                mark.place(row);
            }
            if (aim === Swipe.Pulls)
                by = Swipe.follows(dx);
        }
        // The bubble goes back to its place. `chosen`: the finger let it go.
        function letGo(chosen) {
            if (aim !== Swipe.Pulls)
                return;
            const answered = chosen && Swipe.answers(by) ? pulled : "";
            aim = Swipe.Elsewhere;
            back.restart();
            if (answered)
                Chat.replyTo(answered);
        }
        NumberAnimation {
            id: back
            target: view
            property: "by"
            to: 0
            duration: Motion.normal
            easing.type: Easing.OutCubic
            onFinished: view.pulled = ""
        }
        PointHandler {
            acceptedDevices: PointerDevice.TouchScreen
            onActiveChanged: if (active) view.aim = Swipe.Unclear
            onPointChanged: if (active) view.follow(point)
            // Of a finger that was gone before the other one took it.
            onGrabChanged: transition => { if (transition === PointerDevice.UngrabPassive && !pulling.active) view.letGo(true); }
            onCanceled: if (!pulling.active) view.letGo(false)
        }
        DragHandler {
            id: pulling
            acceptedDevices: PointerDevice.TouchScreen
            target: null
            yAxis.enabled: false
            // Nobody else has the finger before it is plain that it pulls.
            dragThreshold: view.aim === Swipe.Pulls ? 1 : 10000
            grabPermissions: PointerHandler.CanTakeOverFromAnything
            onGrabChanged: transition => { if (transition === PointerDevice.UngrabExclusive) view.letGo(true); }
            onCanceled: view.letGo(false)
        }
        // With a mouse, two clicks do. What can be clicked in a bubble has its
        // own use for them.
        TapHandler {
            acceptedDevices: PointerDevice.Mouse | PointerDevice.TouchPad
            onDoubleTapped: point => {
                const row = view.answerable(point.scenePosition);
                if (row && !row.takesClicks(row.mapFromItem(null, point.scenePosition)))
                    Chat.replyTo(row.message);
            }
        }
        Connections {
            target: Chat
            function onSent() {
                // One that is on its way there goes on.
                if (!view.stuck || !glide.running)
                    view.toEnd();
                view.untouched = false;
            }
            function onOpened() {
                day.told = false;
                view.toEnd();
                view.untouched = true;
                view.opens = true;
                view.look();
            }
            function onRowsAboutToBeInserted(parent, first) {
                if (first > 0 || view.last)
                    return;
                view.last = view.itemAtIndex(0);
                view.lastTop = view.last?.y ?? 0;
                // Whatever becomes of it.
                Qt.callLater(() => { view.last = null; });
            }
            function onArrived(rows) {
                view.opens = false;
                if (!view.stuck || !Motion.on)
                    return;
                view.forceLayout();
                view.drift(view.last ? view.lastTop - view.last.y : 0);
                view.last = null;
                for (const row of rows)
                    view.itemAtIndex(row)?.rise();
            }
            function onReloaded() {
                view.toEnd();
                view.untouched = false;
                view.look();
            }
            function onCame() {
                view.fresh = -1;
                if (!view.stuck)
                    ++view.missed;
            }
            function onNewsFound(row) {
                view.untouched = true;
                view.goToNews(row);
            }
            // Whoever is reading something else by now is left there.
            function onNewsMoved(row) {
                if (view.untouched)
                    view.goToNews(row);
            }
            function onReached(row, message) {
                // It may be on its way to the end, which would have the last word.
                view.rest();
                view.fresh = -1;
                view.untouched = false;
                view.stuck = false;
                view.sought = message;
                light.restart();
                Qt.callLater(view.goTo, row);
            }
            // A page that did not fill the view asks for the next one.
            function onPaged(asked) { Qt.callLater(view.wantOlder, asked); }
        }
    }

    HoverBar {
        id: hover
        objectName: "hover-bar"
        messages: view
        // A bubble that is pulled aside goes under it.
        allowed: !(Ui.host?.narrow ?? true) && view.visible && view.enabled && view.pulled === ""
    }
    HoverHandler {
        acceptedDevices: PointerDevice.Mouse | PointerDevice.TouchPad
        onPointChanged: {
            const at = page.mapToItem(view, point.position.x, point.position.y);
            if (hovered && at.y >= 0 && at.y < view.height)
                hover.pointAt(at.x, at.y);
            else
                hover.hide();
        }
        onHoveredChanged: if (!hovered) hover.hide()
    }

    // By then the entry and all that is around the messages has its place.
    Timer { id: opening; interval: 300; onTriggered: view.fresh = -1 }
    // The one that was asked for stands out for a second.
    Timer { id: light; interval: 1000; onTriggered: view.sought = "" }

    // The circle that comes up where a bubble was that is pulled.
    Item {
        id: mark
        objectName: "reply-mark"
        readonly property bool ready: Swipe.answers(view.by)
        function place(row) {
            const bubble = row.mapToItem(page, row.bubble.x, row.bubble.y + row.bubble.height / 2);
            x = bubble.x + 8;
            y = Math.max(view.y, Math.min(bubble.y - height / 2, view.y + view.height - height));
        }
        visible: view.aim === Swipe.Pulls && view.pulled !== ""
        width: 32
        height: 32
        opacity: Swipe.part(view.by)
        // From here on letting go answers it.
        onReadyChanged: if (ready) pops.run()
        Pop { id: pops; target: circle }
        Rectangle {
            id: circle
            anchors.fill: parent
            radius: 16
            color: mark.ready ? Theme.accent : Theme.card
            border.width: mark.ready ? 0 : 1
            border.color: Theme.line
            Icon { anchors.centerIn: parent; name: "reply"; size: 18; color: mark.ready ? Theme.onAccent : Theme.text }
        }
    }

    // What goes on, where the older messages come in or else where the messages
    // would be.
    component Chip: Item {
        id: chip
        property string says
        readonly property bool shown: Chat.open && page.over === "" && Chat.says === says
        anchors.horizontalCenter: view.horizontalCenter
        y: view.count === 0 ? view.y + (view.height - height) / 2 : view.y + 8
        enabled: shown
        visible: opacity > 0
        opacity: shown ? 1 : 0
        Behavior on opacity { enabled: chip.shown; NumberAnimation { duration: Motion.quick } }
    }
    Chip {
        objectName: "chat-loading"
        says: "loading"
        width: 40
        height: 40
        Rectangle { anchors.fill: parent; radius: 20; color: Theme.card; border.width: 1; border.color: Theme.line }
        Spinner { anchors.centerIn: parent; size: 24 }
    }
    Chip {
        says: "failed"
        width: again.width
        height: again.height
        TextButton {
            id: again
            objectName: "chat-failed"
            width: Math.min(implicitWidth, page.width - 24)
            text: T.of("Could not load. Try again")
            onClicked: Chat.tryAgain()
            background: Rectangle {
                radius: height / 2
                color: again.pressed ? Qt.tint(Theme.card, Theme.press) : again.hovered ? Qt.tint(Theme.card, Theme.hover) : Theme.card
                border.width: again.visualFocus ? 2 : 1
                border.color: again.visualFocus ? Theme.accentText : Theme.line
            }
        }
    }
    Chip {
        objectName: "chat-empty"
        says: "empty"
        width: greeting.width
        height: greeting.height
        Greeting { id: greeting; visible: parent.shown; most: page.width - 24 }
    }

    // Of which day those are at the top, while the user scrolls and for a moment
    // after that. Nothing under it is kept from a finger.
    Rectangle {
        id: day
        objectName: "day-chip"
        property bool told: false
        readonly property bool shown: told && Chat.open && page.over === "" && Chat.says === ""
        function tell() {
            const text = view.dayOnTop(44);
            told = text !== "";
            if (told)
                of.text = text;
            stays.restart();
        }
        anchors.horizontalCenter: view.horizontalCenter
        y: view.y + 8
        width: of.width + 24
        height: of.height + 8
        radius: Math.min(12, height / 2)
        color: Theme.card
        border.width: 1
        border.color: Theme.line
        visible: opacity > 0
        opacity: shown ? 1 : 0
        Behavior on opacity { NumberAnimation { duration: Motion.normal } }
        Txt {
            id: of
            anchors.centerIn: parent
            font.pixelSize: Theme.small
            font.weight: Font.Bold
            wrapMode: Text.NoWrap
        }
        Timer { id: stays; interval: 1500; onTriggered: day.told = false }
    }

    // The way back to the newest message, and how many came since it is out of
    // sight.
    IconButton {
        id: toEnd
        objectName: "to-end"
        // How a recording is locked is said in its place.
        readonly property bool shown: Chat.open && page.over === "" && !view.stuck && view.count > 0 && view.fromEnd >= 1 && Recorder.look !== "held"
        anchors { right: view.right; rightMargin: 12; bottom: view.bottom; bottomMargin: 12 }
        rim: 0
        filled: true
        fill: Theme.card
        ink: Theme.text
        name: "down"
        text: T.of("Go to the newest messages")
        enabled: shown
        visible: opacity > 0
        opacity: shown ? 1 : 0
        Behavior on opacity { NumberAnimation { duration: Motion.quick } }
        onClicked: view.glideToEnd()
        Rectangle { anchors.fill: parent; radius: width / 2; color: "transparent"; border.width: 1; border.color: Theme.line }
        CountBadge {
            objectName: "to-end-count"
            anchors { horizontalCenter: parent.horizontalCenter; verticalCenter: parent.top }
            count: view.missed
        }
    }

    Composer {
        id: composer
        visible: Chat.open && Chat.writes
        // What is only out of sight would keep the keyboard.
        enabled: page.over === "" && Chat.writes
        anchors { left: parent.left; right: parent.right; bottom: parent.bottom }
        height: !Chat.open ? 0 : Chat.writes ? implicitHeight : gone.height
        most: page.most
        // What is being recorded for a group that was left is not sent.
        readonly property bool writes: Chat.writes
        onWritesChanged: if (!writes) rest()
    }
    // Nothing is written in a group that was left.
    Rectangle {
        id: gone
        objectName: "chat-left"
        visible: Chat.open && !Chat.writes
        anchors { left: parent.left; right: parent.right; bottom: parent.bottom }
        height: 60
        color: Theme.window
        Rectangle { width: parent.width; height: 1; color: Theme.line }
        Txt {
            anchors.centerIn: parent
            width: Math.min(Math.ceil(implicitWidth), parent.width - 32)
            text: T.of("You left this group")
            color: Theme.dim
            horizontalAlignment: Text.AlignHCenter
        }
    }

    Loader {
        id: covering
        anchors { top: header.bottom; left: parent.left; right: parent.right; bottom: parent.bottom }
        active: page.over === "search" || page.over === "media"
        sourceComponent: page.over === "search" ? found : media
    }
    Rectangle {
        id: place
        visible: page.over === "details"
        anchors { top: header.bottom; left: parent.left; right: parent.right; bottom: parent.bottom }
        color: Theme.window
        MouseArea { anchors.fill: parent }
    }
    Component {
        id: found
        ChatSearch {
            most: page.most
            onWanted: message => Chat.reach(message)
        }
    }
    Component { id: media; SharedMedia { most: page.most } }

    // Files over the conversation, from another program.
    DropSpot {
        id: spot
        objectName: "drop-spot"
        anchors { top: header.bottom; left: parent.left; right: parent.right; bottom: parent.bottom }
        visible: Chat.open && Chat.writes && page.over === ""
        Rectangle {
            objectName: "drop-frame"
            visible: spot.over
            anchors.fill: parent
            color: Qt.alpha(Theme.window, 0.85)
            DashesItem { anchors { fill: parent; margins: 12 } radius: 16; color: Theme.accentText }
            Txt {
                anchors.centerIn: parent
                width: Math.min(implicitWidth, parent.width - 64)
                text: T.fill("Drop to send to {}", Chat.name)
                font.pixelSize: Theme.fontSize + 3
                font.weight: Font.DemiBold
                horizontalAlignment: Text.AlignHCenter
            }
        }
    }

    // Beside the list, while no chat is chosen.
    EmptyState {
        objectName: "no-chat"
        visible: !Chat.open
        anchors.centerIn: parent
        width: Math.min(400, page.width - 48)
        picture: "qrc:/icons/app.confluence.Confluence.svg"
        title: T.of("Choose a chat to start")
        help: T.of("Ctrl+K to search")
    }
}
