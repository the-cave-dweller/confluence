// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#pragma once
#include <QList>
#include <algorithm>
#include <optional>

// Which part of a conversation is loaded and what to ask for to go on: first
// the daemon's store, then the network. Only the arithmetic, so that it can be
// tested; `Conversation` makes the requests.
class Paging
{
public:
    // Messages fetched from the store at a time.
    static constexpr int PAGE = 40;

    // Whether there may be older messages, and whether the store has them.
    bool more() const { return store_ || network_; }
    bool fromStore() const { return store_; }
    // Time of the oldest message of the loaded part.
    std::optional<qint64> oldest() const { return oldest_; }

    struct Page {
        std::optional<qint64> before;
        int limit;
        bool operator==(const Page &) const = default;
    };
    // What to ask the store for. Several messages can share the time of the
    // oldest one (an album, a burst within one second) and only some of them
    // may be loaded, so the page starts at that time again and is made longer
    // by the `loaded` ones of that time, which come back with it.
    Page next(qsizetype loaded) const;

    // A message is in the list.
    void shown(qint64 time) { oldest_ = oldest_ ? std::min(*oldest_, time) : time; }
    void storeAnswered(bool more);
    void networkAnswered(bool more);

    // Whether a message the daemon reports lies before the loaded part while
    // the store still has pages. It is left for its page: shown at once it
    // would become the oldest, and paging would jump over all in between.
    bool beyond(qint64 time) const { return store_ && oldest_ && time <= *oldest_; }

    // Rows of new messages, given the times of the loaded ones, the newest
    // first. One that is reported goes after those of its own time.
    static int reportedRow(const QList<qint64> &times, qint64 time);
    // A page comes oldest first in the order of the store, which times alone
    // do not give: each message goes right after the page's previous one, at
    // row `previous`; the first one (-1) before the loaded ones of its time.
    static int pageRow(const QList<qint64> &times, int previous, qint64 time);

    // How long to rest after a request for older messages failed, and whether
    // to ask again by itself then. That it failed does not mean that there is
    // no more: the account may be connecting, or the phone asleep. One the
    // user `asked` for by scrolling can be asked for again the same way. One
    // made on opening a chat with little in it, which cannot be scrolled, is
    // repeated a few times, ever more slowly.
    struct Rest {
        int ms;
        bool again;
        bool operator==(const Rest &) const = default;
    };
    Rest failed(bool asked);
    // The rest after the first failure. Tests shorten it.
    static inline int restMs = 5'000;

private:
    bool store_ = true, network_ = true;
    std::optional<qint64> oldest_;
    int tries_ = 0;
};
