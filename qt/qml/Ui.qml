// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
pragma Singleton
import QtQuick

// What any screen can ask of the window: questions, menus and files.
QtObject {
    // Set by the window once it is made.
    property var host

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

    // `buttons.action` runs `yes`; anything else that closes it runs `no`.
    function ask(title, text, action, destructive, yes, no) {
        host.asker.start({ title: title, text: text, action: action, destructive: destructive, yes: yes, no: no });
    }
    // The same with a line to write in, given to `yes`.
    function prompt(title, text, label, secret, action, yes) {
        host.asker.start({ title: title, text: text, action: action, label: label, secret: secret, yes: yes });
    }
    // `entries`: [{text, icon, run, checked}], next to an item or at a point of
    // it. `reactions`: {mine, run(emoji)} puts a row of them on top.
    function menu(item, entries, position, reactions) {
        host.menus.show(item, entries, position, reactions);
    }
    // `kind`: open, several, folder, save. `done` gets a list of addresses.
    function files(kind, options, done) {
        host.files.start(kind, options, done);
    }
}
