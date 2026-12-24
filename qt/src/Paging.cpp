// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#include "Paging.h"

#include <algorithm>

namespace {

// Every try may reach the network, or the user's phone: it is not asked
// without end.
constexpr int TRIES = 5;
// The longest rest, in rests after a first failure: a minute.
constexpr int LONGEST = 12;

} // namespace

rows::Put rows::put(const QList<Row> &rows, const QString &id, Place place, const QString &replaces, const Way &way)
{
    const auto rowOf = [&rows](const QString &id) {
        const auto at = id.isEmpty() ? rows.end() : std::find_if(rows.begin(), rows.end(), [&id](const Row &row) { return row.id == id; });
        return at == rows.end() ? -1 : int(at - rows.begin());
    };
    int from = rowOf(id);
    if (from < 0)
        from = rowOf(replaces);
    if (from >= 0 && rows[from].place == place)
        return {Put::Stays, from, from};
    QList<Row> rest = rows;
    if (from >= 0)
        rest.removeAt(from);
    const auto row = [&rest](auto before) { return int(std::partition_point(rest.begin(), rest.end(), before) - rest.begin()); };
    // Before every one that is not newer: equal ones keep the order they
    // arrived in.
    const int newest = row([place](const Row &row) { return row.place > place; });
    const int oldest = row([place](const Row &row) { return row.place >= place; });
    int to = newest;
    if (way.paged) {
        // A page comes in the order of the store, which places alone do not
        // give: a message goes right after the one before it in the page, and
        // the first one before the loaded ones of its own place.
        const auto after = way.after.isEmpty() ? rest.end() : std::find_if(rest.begin(), rest.end(), [&way](const Row &row) { return row.id == way.after; });
        to = after == rest.end() ? oldest : std::clamp(int(after - rest.begin()), newest, oldest);
    }
    if (from < 0)
        return {Put::New, -1, to};
    return {from == to ? Put::Stays : Put::Moves, from, to};
}

Paging::Page Paging::next(qsizetype loaded) const
{
    if (!oldest_)
        return {std::nullopt, PAGE};
    return {*oldest_ + 1, PAGE + int(loaded)};
}

void Paging::storeAnswered(bool more)
{
    store_ = more;
    tries_ = 0;
}

void Paging::networkAnswered(bool more)
{
    network_ = more;
    // What it gave is in the store now, and only its newest part is reported.
    store_ = true;
    tries_ = 0;
}

Paging::Rest Paging::failed(bool asked)
{
    if (asked)
        return {restMs, false};
    ++tries_;
    return {restMs * std::min(1 << std::min(tries_ - 1, 8), LONGEST), tries_ <= TRIES};
}

Hunt::Step Hunt::step(bool here, Paging::Source next)
{
    if (here)
        return Show;
    if (next == Paging::Source::None)
        return GiveUp;
    // A page of the network is counted as it is asked for, not again as it is
    // read.
    const bool counted = fetched_ && next == Paging::Source::Store;
    fetched_ = next == Paging::Source::Network;
    if (!counted && --left_ < 0)
        return GiveUp;
    return Ask;
}

std::optional<Back::From> Back::ask()
{
    if (ended_ || asking_)
        return {};
    asking_ = true;
    return last_;
}

void Back::took(const std::optional<From> &last, bool more)
{
    asking_ = false;
    if (last)
        last_ = *last;
    // An empty page would be asked for again without end.
    ended_ = !more || !last;
}
