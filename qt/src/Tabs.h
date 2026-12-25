// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#pragma once
#include <QJsonArray>
#include <QJsonObject>
#include <QStringList>
#include <QVariantMap>
#include <functional>
#include <optional>

// What the list of chats shows: the tab of a network, the toggles beside the
// tabs, and the account that narrows a tab down. `ChatList` holds the choice,
// and these are its rules. The network of a chat is the one of
// `networks::of`: empty while its account is not known.

// Whether there is something to read in a chat, or the user marked it so.
bool isUnread(const QJsonObject &chat);

// How many chats the archive has, and how many of those are unread, muted ones
// too.
struct Archived {
    int chats = 0, unread = 0;
    bool operator==(const Archived &) const = default;
};

// What the user looks at.
struct Choice {
    // Id of a network; empty is the tab with all of them.
    QString tab;
    bool unread = false, groups = false;
    // The one account to show of a tab that several share, or empty.
    QString account;

    bool operator==(const Choice &) const = default;

    // As it was left the last time, by the group `interface` of the settings.
    static Choice remembered(const QVariantMap &settings);
    // What that group has to be told when the user changes `before` into this.
    // `kept` is what it holds, once that is known. The list may have gone
    // somewhere by itself since, which goes along: what comes back the next
    // time is something that was on screen, and not a mixture. The account is
    // not kept between runs.
    QJsonObject changes(const Choice &before, const std::optional<Choice> &kept) const;

    // Whether the list has a chat of this network. Archived ones only show up
    // when searched for, and in the archive. One that `stays` was opened, and
    // does not go from under the user because it is read by that.
    bool shows(const QJsonObject &chat, const QString &network, bool stays) const;
    // Whether the archive has it. The toggles are for the list, and leave it
    // as it is.
    bool archives(const QJsonObject &chat, const QString &network) const;
    // What the archive has of these. `networkOf` gives the network of a chat.
    Archived archived(const QList<QJsonObject> &chats, const std::function<QString(const QJsonObject &)> &networkOf) const;
    // The same, with as little changed as it takes for the list to have a chat
    // that was opened from outside of it.
    Choice revealing(const QJsonObject &chat, const QString &network, bool stays) const;
    // What the list says when it has nothing to show because of a toggle.
    QString nothing() const;

private:
    // Whether it is of the tab, and through the account that was chosen.
    bool isIn(const QJsonObject &chat, const QString &network) const;
};

// What there is to choose from.
struct Overview {
    // A network with chats in the list.
    struct Tab {
        QString network;
        // Unread chats that are not muted.
        int unread = 0;
        // The accounts with chats of this network, in the order linked.
        QStringList accounts;
    };
    // In the order they are shown.
    QList<Tab> tabs;
    // Unread chats that are not muted, of every network.
    int unread = 0;
    // Chats that are not archived, and networks with any chat.
    int chats = 0, networks = 0;

    static Overview of(const QJsonArray &accounts, const QList<QJsonObject> &chats);

    // Whether there is anything to separate.
    bool hasTabs() const { return tabs.size() > 1; }
    bool hasToggles() const;
    // The accounts that share a tab, when there are several.
    QStringList sharing(const QString &tab) const;
    // What is left of a choice: nothing is hidden by a tab or a toggle that is
    // not there.
    Choice settle(Choice choice) const;
    // Whether the chats carry the mark of their network. A search finds chats
    // of all of them, whatever the tab is.
    bool marks(const Choice &choice, bool searching) const;
    // The tab at a place, from zero, where the one with everything is.
    std::optional<QString> at(int place) const;
    // The tab beside `tab`, and from the last one back to the first.
    QString beside(const QString &tab, bool forward) const;
};

// What the header says of the connections: nothing while all is well. `names`
// is what it is about, and empty when it is everything there is.
struct Trouble {
    QString names, state;

    bool operator==(const Trouble &) const = default;
    static Trouble of(const QJsonArray &accounts);
};
