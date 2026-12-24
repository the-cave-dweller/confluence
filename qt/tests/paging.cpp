// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#include "Paging.h"
#include "Tests.h"

namespace {

struct Message {
    qint64 time;
    int id;
    bool operator==(const Message &) const = default;
};
// Oldest first, as the store keeps them.
using Store = QList<Message>;

struct Answer {
    Store page;
    bool more;
};

// A page of the store. An older daemon cuts it at `limit` wherever that falls;
// the present one never cuts messages of one time and gives more than `limit`.
Answer ask(const Store &store, const Paging::Page &page, bool cuts)
{
    qsizetype end = store.size();
    while (page.before && end > 0 && store[end - 1].time >= *page.before)
        --end;
    qsizetype from = std::max<qsizetype>(0, end - page.limit);
    while (!cuts && from > 0 && store[from - 1].time == store[from].time)
        --from;
    return {store.mid(from, end - from), from > 0};
}

QList<qint64> timesOf(const Store &shown)
{
    QList<qint64> out;
    for (const Message &m : shown)
        out.append(m.time);
    return out;
}

// Puts a page in the list on screen, which has the newest first.
void merge(Paging &paging, Store &shown, const Store &page)
{
    int previous = -1;
    for (const Message &m : page) {
        int row = int(shown.indexOf(m));
        if (row < 0) {
            row = Paging::pageRow(timesOf(shown), previous, m.time);
            shown.insert(row, m);
            paging.shown(m.time);
        }
        previous = row;
    }
}

qsizetype loadedOfTheOldest(const Paging &paging, const Store &shown)
{
    return std::count_if(shown.begin(), shown.end(), [&](const Message &m) { return m.time == paging.oldest(); });
}

// Pages through the whole store and returns what is on screen, oldest first.
Store readAll(const Store &store, bool cuts, Paging paging = {}, Store shown = {})
{
    for (int pages = 0; paging.fromStore(); ++pages) {
        if (pages > 50)
            return {};
        const Answer answer = ask(store, paging.next(loadedOfTheOldest(paging, shown)), cuts);
        merge(paging, shown, answer.page);
        paging.storeAnswered(answer.more);
    }
    std::reverse(shown.begin(), shown.end());
    return shown;
}

} // namespace

class PagingTest : public QObject
{
    Q_OBJECT
    void bothDaemons()
    {
        QTest::addColumn<bool>("cuts");
        QTest::newRow("a daemon that cuts a page anywhere") << true;
        QTest::newRow("a daemon that keeps one time together") << false;
    }

private Q_SLOTS:
    void theFirstPageHasNoTime()
    {
        const Paging paging;
        QVERIFY(paging.more() && paging.fromStore());
        QCOMPARE(paging.next(0), (Paging::Page{std::nullopt, 40}));
        // Nothing lies beyond what is not known yet.
        QVERIFY(!paging.beyond(0));
    }

    void thePageAfterStartsAtTheTimeOfTheOldest()
    {
        Paging paging;
        paging.shown(9000);
        paging.shown(7000);
        paging.shown(8000);
        QCOMPARE(paging.oldest(), 7000);
        QCOMPARE(paging.next(1), (Paging::Page{7001, 41}));
        QCOMPARE(paging.next(26), (Paging::Page{7001, 66}));
    }

    // Ten pictures of one album, split by the edge of the first page.
    void anAlbumAtTheEdgeOfAPage_data() { bothDaemons(); }
    void anAlbumAtTheEdgeOfAPage()
    {
        QFETCH(const bool, cuts);
        Store store;
        for (int i = 0; i < 60; ++i)
            store.append({i >= 15 && i < 25 ? 15'000 : i * 1000, i});
        QCOMPARE(readAll(store, cuts), store);
    }

    // More messages of one time than fit in a page.
    void oneTimeLongerThanAPage_data() { bothDaemons(); }
    void oneTimeLongerThanAPage()
    {
        QFETCH(const bool, cuts);
        Store store;
        for (int i = 0; i < 130; ++i)
            store.append({7000, i});
        for (int i = 0; i < 20; ++i)
            store.append({8000 + i, 130 + i});
        QCOMPARE(readAll(store, cuts), store);
    }

    void aMessageBeyondTheLoadedOnesWaitsForItsPage()
    {
        Store store;
        for (int i = 0; i < 200; ++i)
            store.append({i * 1000, i});
        Paging paging;
        Store shown;
        const Answer first = ask(store, paging.next(0), false);
        merge(paging, shown, first.page);
        paging.storeAnswered(first.more);

        QVERIFY(paging.beyond(5000));
        QVERIFY(paging.beyond(160'000));
        QVERIFY(!paging.beyond(160'001));
        // Shown at once it would be the oldest, and all in between never loaded.
        QCOMPARE(readAll(store, false, paging, shown), store);

        // With the store at its end there is no page to wait for.
        paging.storeAnswered(false);
        QVERIFY(!paging.beyond(5000));
    }

    void messagesOfOneTimeKeepTheOrderOfTheStore()
    {
        // 1, 2 and 3 share a time; 2 was reported before the page came.
        const Store store{{1000, 0}, {5000, 1}, {5000, 2}, {5000, 3}, {9000, 4}};
        Paging paging;
        Store shown{{9000, 4}, {5000, 2}};
        paging.shown(9000);
        paging.shown(5000);
        QCOMPARE(readAll(store, false, paging, shown), store);
        // And one that is older than those of its time on screen goes before them.
        QCOMPARE(Paging::pageRow({9000, 5000, 5000, 1000}, -1, 5000), 3);
        QCOMPARE(Paging::pageRow({9000, 5000, 5000, 1000}, 3, 5000), 3);
        QCOMPARE(Paging::pageRow({9000, 5000, 5000, 1000}, 2, 5000), 2);
        QCOMPARE(Paging::pageRow({9000, 5000, 5000, 1000}, 3, 9500), 0);
    }

    void aReportedMessageGoesAfterThoseOfItsTime()
    {
        QCOMPARE(Paging::reportedRow({}, 5), 0);
        QCOMPARE(Paging::reportedRow({9, 5, 5, 1}, 10), 0);
        QCOMPARE(Paging::reportedRow({9, 5, 5, 1}, 5), 1);
        QCOMPARE(Paging::reportedRow({9, 5, 5, 1}, 0), 4);
    }

    void firstTheStoreThenTheNetwork()
    {
        Paging paging;
        paging.storeAnswered(true);
        QVERIFY(paging.fromStore());
        paging.storeAnswered(false);
        QVERIFY(paging.more() && !paging.fromStore());
        // What the network gives is read from the store, also the last of it.
        paging.networkAnswered(false);
        QVERIFY(paging.more() && paging.fromStore());
        paging.storeAnswered(false);
        QVERIFY(!paging.more());
    }

    void aFailureDoesNotEndIt()
    {
        Paging paging;
        paging.storeAnswered(false);
        const int rest = Paging::restMs;
        // Asked for by the user: again when he scrolls, not by itself.
        for (int i = 0; i < 10; ++i)
            QCOMPARE(paging.failed(true), (Paging::Rest{rest, false}));
        QVERIFY(paging.more());

        for (const int times : {1, 2, 4, 8, 12})
            QCOMPARE(paging.failed(false), (Paging::Rest{rest * times, true}));
        QCOMPARE(paging.failed(false), (Paging::Rest{rest * 12, false}));
        for (int i = 0; i < 100; ++i)
            QCOMPARE(paging.failed(false), (Paging::Rest{rest * 12, false}));
        QVERIFY(paging.more());

        // One that goes well starts the count again.
        paging.networkAnswered(true);
        QCOMPARE(paging.failed(false), (Paging::Rest{rest, true}));
    }
};

CONFLUENCE_TEST(PagingTest, "paging")
#include "paging.moc"
