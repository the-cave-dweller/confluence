// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#include "Paging.h"

namespace {

// Every try may reach the network, or the user's phone: it is not asked
// without end.
constexpr int TRIES = 5;
// The longest rest, in rests after a first failure: a minute.
constexpr int LONGEST = 12;

} // namespace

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

int Paging::reportedRow(const QList<qint64> &times, qint64 time)
{
    return int(std::partition_point(times.begin(), times.end(), [time](qint64 t) { return t > time; }) - times.begin());
}

int Paging::pageRow(const QList<qint64> &times, int previous, qint64 time)
{
    const int newest = reportedRow(times, time);
    const int oldest = int(std::partition_point(times.begin(), times.end(), [time](qint64 t) { return t >= time; }) - times.begin());
    return previous < 0 ? oldest : std::clamp(previous, newest, oldest);
}

Paging::Rest Paging::failed(bool asked)
{
    if (asked)
        return {restMs, false};
    ++tries_;
    return {restMs * std::min(1 << std::min(tries_ - 1, 8), LONGEST), tries_ <= TRIES};
}
