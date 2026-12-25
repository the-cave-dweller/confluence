// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#include "Places.h"

#include <algorithm>

namespace {

// Most messages asked for at once to show the first unread one, and those
// before it that are shown with it.
constexpr int MOST_NEW = 200, BEFORE_NEW = 10;

} // namespace

int places::firstPage(int unread)
{
    return std::max(Paging::PAGE, std::min(unread, MOST_NEW - BEFORE_NEW) + BEFORE_NEW);
}

bool places::isReceived(const QJsonObject &message)
{
    return !message["outgoing"].toBool() && message["content"]["type"].toString() != QLatin1String("notice");
}

std::optional<places::Mark> places::unreadPlace(const QList<bool> &received, int unread)
{
    std::optional<Mark> out;
    int left = unread;
    for (int row = 0; row < received.size() && left > 0; ++row)
        if (received[row])
            out = Mark{row, --left};
    return out;
}

bool places::goesOn(Paging::Source next, int fruitless)
{
    return next == Paging::Source::Store || (next == Paging::Source::Network && fruitless < FRUITLESS);
}

places::Says places::says(const Facts &facts)
{
    if (facts.waits.value_or(0) >= LATE_MS)
        return Says::Loading;
    // Also while it is tried again, until that takes its time.
    if (facts.failed)
        return facts.empty || facts.nearStart ? Says::Failed : Says::Nothing;
    return facts.empty && !facts.more && !facts.waits ? Says::Empty : Says::Nothing;
}
