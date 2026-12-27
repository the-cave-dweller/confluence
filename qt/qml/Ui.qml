// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
pragma Singleton
import QtQuick
import Confluence

// What any screen can ask of the window: questions, menus and files.
QtObject {
    // Set by the window once it is made.
    property var host
    function shareWhatsapp(path) { host.official("share", path); }

    // What covers the window, the one on top at the end. A short note is shown
    // over the one the user looks at, so each screen says when it opens and
    // when it closes.
    property var covers: []
    readonly property Item surface: covers.length > 0 ? covers[covers.length - 1] : host?.ground ?? null
    function cover(item) {
        covers = covers.filter(other => other !== item).concat([item]);
    }
    function uncover(item) {
        covers = covers.filter(other => other !== item);
    }

    // The message whose menu is open: its bubble stands out. And how far the
    // messages move up so that the menu does not cover it.
    property string marked
    // And the chat whose menu is, as `ChatMenu.key` names it.
    property string about
    property real lift: 0

    // `action` runs `yes`; anything else that closes it runs `no`.
    function ask(title, text, action, destructive, yes, no) {
        host.asker.start({ title: title, text: text, action: action, destructive: destructive, yes: yes, no: no });
    }
    // Before something of a chat is lost. `question`: {title, text, action} and,
    // where the other side can lose it too, the words of a `tick` with those
    // that are true once it is on. `yes` gets whether it is.
    function warn(question, yes) {
        host.asker.start(Object.assign({ destructive: true, yes: yes }, question));
    }
    // The same with a line to write in, given to `yes`. `first` stands in it
    // already.
    function prompt(title, text, label, secret, action, yes, first) {
        host.asker.start({ title: title, text: text, action: action, label: label, secret: secret, yes: yes, first: first });
    }
    // The same with something to choose in it. `content` makes an item with an
    // `answer`, given to `yes`, and says in `ready` whether there is one.
    function askWith(content, title, text, action, destructive, yes) {
        host.asker.start({ title: title, text: text, action: action, content: content, destructive: destructive, yes: yes });
    }
    // The recovery key of an account whose encrypted history is locked.
    function unlock(account) {
        prompt(T.of("Unlock encrypted history"), T.of("Enter the account's recovery key to read encrypted messages on this device."),
            T.of("Recovery key"), true, T.of("Unlock"), key => Accounts.unlock(account, key));
    }
    // Two ways to do something that cannot be undone: `ways` is
    // [{text, run}], the last one the farthest-reaching.
    function choose(title, text, ways) {
        host.asker.start({ title: title, text: text, ways: ways });
    }
    // `entries`: [{text, icon, run, checked, danger}], next to an item or at a
    // point of it. One with `entries` of its own shows those instead, and one
    // that `stays` leaves the menu open. `more`:
    // `sheet`, at the foot of a narrow window; `reactions`, {mine, run(emoji)},
    // a row of them on top; `message` or `chat`, the one it is about.
    function menu(item, entries, position, more) {
        host.menus.show(item, entries, position, more ?? {});
    }
    // Any emoji there is, given to `run`.
    function emoji(run) {
        host.emojis.choose(run);
    }
    // `kind`: open, several, folder, save. `done` gets a list of addresses.
    function files(kind, options, done) {
        host.files.start(kind, options, done);
    }
}
