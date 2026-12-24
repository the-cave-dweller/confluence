// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
pragma Singleton
import QtQuick
import Confluence

// What the entries of the menu of a message do, wherever it is shown.
QtObject {
    // `from`: who has the message, `Chat` or `Gallery`. `only`: the names of
    // the entries that make sense where it is; all of them without it.
    function entriesOf(from, message, only) {
        const about = from.menuOf(message);
        const out = [];
        for (const entry of about.entries ?? []) {
            if (only && !only.includes(entry.name))
                continue;
            const run = network => {
                if (!isHere(about))
                    return;
                // As it is by now: it may have been sent, changed or deleted
                // while the menu was open.
                const now = from.menuOf(message);
                if ((now.entries ?? []).some(one => one.name === entry.name))
                    act(entry.name, now, network);
            };
            const row = { text: entry.text, icon: entry.icon, danger: entry.name === "delete", run: () => run(about.keep[0]?.network) };
            // Among several networks the user says which.
            if (entry.name === "keep" && about.keep.length > 1)
                row.entries = about.keep.map(place => ({ text: place.title, icon: place.icon, run: () => run(place.network) }));
            out.push(row);
        }
        return out;
    }
    // Whether its conversation is still the one on screen: a notification can
    // bring another while a menu or a question is open.
    function isHere(about) {
        return Chat.account === about.account && Chat.chat === about.chat;
    }
    function act(name, about, network) {
        const id = about.message;
        switch (name) {
        case "retry":
            Chat.resend(id, false);
            break;
        case "as-audio":
            Chat.resend(id, true);
            break;
        case "reply":
            Chat.replyTo(id);
            break;
        case "copy":
            App.copy(about.text);
            break;
        case "forward":
            Ui.host.forward(about);
            break;
        case "edit":
            Chat.edit(id);
            break;
        case "save":
            Ui.files("save", { name: about.copyName }, files => Chat.saveCopy(about.path, files[0]));
            break;
        case "open-with":
            App.openWith(about.path);
            break;
        case "keep":
            Chat.saveSticker(id, network);
            break;
        case "drop":
            Chat.dropFile(id);
            break;
        case "details":
            Ui.host.details(about);
            break;
        case "delete":
            remove(about);
            break;
        }
    }
    // One that did not leave is nobody else's, and goes at once.
    function remove(about) {
        const go = forEveryone => {
            if (isHere(about))
                Chat.remove(about.message, forEveryone);
        };
        if (about.atOnce) {
            go(false);
            return;
        }
        const ways = [{ text: T.of("Delete for me"), run: () => go(false) }];
        if (about.everyone)
            ways.push({ text: T.of("Delete for everyone"), run: () => go(true) });
        Ui.choose(T.of("Delete"), about.line, ways);
    }
}
