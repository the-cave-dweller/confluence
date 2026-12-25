// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#pragma once
#include "Paging.h"

#include <QJsonObject>
#include <QList>
#include <optional>

// What a conversation shows around its messages: where the new ones begin, and
// that it is loading, failed or has nothing. Only what follows from what.
namespace places {

// Loading is only worth a word when it takes longer than this.
constexpr int LATE_MS = 200;
// Pages an empty list asks the network for by itself.
constexpr int FRUITLESS = 2;

// How many messages a chat opens with: all that are new and a few before them,
// up to what one request may ask for.
int firstPage(int unread);

// Whether somebody else wrote it. What the network says of the chat is not
// counted as unread.
bool isReceived(const QJsonObject &message);

// Where the first message is that was not read yet, among those that are
// loaded, the newest first: `received` tells of each whether somebody else
// wrote it, and `unread` how many of those are new.
struct Mark {
    int row = 0;
    // How many of them lie further back as well: the row is that of the oldest
    // one received then.
    int missing = 0;
    bool operator==(const Mark &) const = default;
};
std::optional<Mark> unreadPlace(const QList<bool> &received, int unread);

// Whether a list without anything in it goes on by itself to what is older:
// nobody can scroll it. `fruitless`: the pages of the network that brought
// nothing to it. What was cleared on this device alone would come again and
// again, and never be shown.
bool goesOn(Paging::Source next, int fruitless);

// What a conversation says besides its messages.
enum class Says {
    Nothing,
    Loading,
    Failed,
    // Nobody has written here.
    Empty,
};
// What that comes from.
struct Facts {
    // There are no messages on the list.
    bool empty = false;
    // Something is on its way, and since how many milliseconds.
    std::optional<qint64> waits = {};
    bool failed = false;
    // The list is near its start, or has nothing to scroll.
    bool nearStart = false;
    // There may be older messages, which come by themselves or are scrolled to.
    bool more = false;
};
Says says(const Facts &facts);

} // namespace places
