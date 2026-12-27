// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#pragma once
#include "Album.h"

#include <QList>
#include <QSet>

// Which messages are seen to arrive, of those the daemon reported at once.
namespace arrivals {

// More than this are there without moving.
constexpr int MOST = 3;

struct Seen {
    // Something came at the end: the list goes there smoothly.
    bool ends = false;
    // The rows of the bubbles that rise, the newest first. One that joined an
    // album is in a bubble that was there.
    QList<int> rise;
    bool operator==(const Seen &) const = default;
};

// `fresh`: the rows that are new, where the newest message has the first one.
// `bubble` gives those that share the bubble of a row.
template<typename Bubble>
Seen of(const QSet<int> &fresh, const Bubble &bubble)
{
    Seen out;
    if (fresh.size() > MOST || !fresh.contains(0))
        return out;
    out.ends = true;
    for (int row = 0; fresh.contains(row);) {
        const album::Run run = bubble(row);
        if (fresh.contains(run.last))
            out.rise.append(run.last);
        row = run.last + 1;
    }
    return out;
}

} // namespace arrivals
