// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
pragma Singleton
import QtQuick
import Confluence

// The menu of a chat, wherever it is shown, and what is asked before anything
// of it is lost.
QtObject {
    function key(account, chat) { return account + "\n" + chat; }

    // Next to `item` or at a point of it, or at the foot of a phone.
    function open(item, account, chat, position) {
        const entries = entriesOf(account, chat);
        if (entries.length > 0)
            Ui.menu(item, entries, position, { sheet: true, chat: key(account, chat) });
    }
    function entriesOf(account, chat) {
        return ChatActs.entriesOf(account, chat).map(entry => {
            const row = { name: entry.name, text: entry.text, icon: entry.icon, danger: entry.danger, run: () => act(account, chat, entry.name) };
            if (entry.spans)
                row.entries = entry.spans.map((span, place) => ({ text: span.text, run: () => ChatActs.mute(account, chat, place) }));
            return row;
        });
    }
    // Asks first about what cannot be taken back.
    function act(account, chat, name) {
        const question = ChatActs.questionOf(account, chat, name);
        if (question.title)
            Ui.warn(question, everyone => ChatActs.run(account, chat, name, everyone === true));
        else
            ChatActs.run(account, chat, name);
    }
}
