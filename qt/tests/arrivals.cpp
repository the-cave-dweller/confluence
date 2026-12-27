// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#include "Arrivals.h"

#include "Tests.h"

using album::Run;

// Which messages are seen to arrive.
class ArrivalsTest : public QObject
{
    Q_OBJECT
    // Every message has a bubble of its own, but for those of `run`.
    static arrivals::Seen seen(const QSet<int> &fresh, Run run = {-1, -1})
    {
        return arrivals::of(fresh, [run](int row) { return row >= run.first && row <= run.last ? run : Run{row, row}; });
    }

private Q_SLOTS:
    void thoseAtTheEndRise()
    {
        QCOMPARE(seen({0}), (arrivals::Seen{true, {0}}));
        QCOMPARE(seen({0, 1, 2}), (arrivals::Seen{true, {0, 1, 2}}));
    }

    void moreThanThreeAreThereAtOnce()
    {
        QCOMPARE(seen({0, 1, 2, 3}), arrivals::Seen());
    }

    // One that comes late goes to its place among the others.
    void whatIsNotAtTheEndDoesNotMove()
    {
        QCOMPARE(seen({}), arrivals::Seen());
        QCOMPARE(seen({1}), arrivals::Seen());
        QCOMPARE(seen({0, 2}), (arrivals::Seen{true, {0}}));
    }

    void anAlbumRisesOnce()
    {
        QCOMPARE(seen({0, 1, 2}, {0, 2}), (arrivals::Seen{true, {2}}));
        QCOMPARE(seen({0, 1, 2}, {0, 1}), (arrivals::Seen{true, {1, 2}}));
        // The bubble that a picture joins was there: only the list goes on.
        QCOMPARE(seen({0}, {0, 2}), (arrivals::Seen{true, {}}));
        QCOMPARE(seen({0, 1}, {1, 3}), (arrivals::Seen{true, {0}}));
    }
};

CONFLUENCE_TEST(ArrivalsTest, "arrivals")
#include "arrivals.moc"
