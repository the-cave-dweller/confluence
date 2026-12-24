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

QString nameOf(const Message &m)
{
    return QString::number(m.id);
}

// Puts a page in the list on screen, which has the newest first.
void merge(Paging &paging, Store &shown, const Store &page)
{
    rows::Way way{true, {}};
    for (const Message &m : page) {
        QList<rows::Row> rows;
        for (const Message &known : std::as_const(shown))
            rows.append({nameOf(known), {known.time, 0}});
        const rows::Put put = rows::put(rows, nameOf(m), {m.time, 0}, {}, way);
        if (put.what == rows::Put::New)
            shown.insert(put.to, m);
        way.after = nameOf(m);
    }
    paging.reaches(shown.isEmpty() ? std::nullopt : std::optional(shown.last().time));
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
    using Put = rows::Put;
    // Rows of these times, called by their number.
    static QList<rows::Row> these(const QList<qint64> &times)
    {
        QList<rows::Row> out;
        for (const qint64 time : times)
            out.append({QString::number(out.size()), {time, 0}});
        return out;
    }
    static Put put(const QList<rows::Row> &rows, Place place) { return rows::put(rows, "new", place, {}, {}); }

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
        paging.reaches(9000);
        paging.reaches(7000);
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
        paging.reaches(5000);
        QCOMPARE(readAll(store, false, paging, shown), store);
    }

    void aReportedMessageGoesAfterThoseOfItsTime()
    {
        const QList<rows::Row> rows = these({9, 5, 5, 1});
        QCOMPARE(put(rows, {10}), (Put{Put::New, -1, 0}));
        QCOMPARE(put(rows, {5}), (Put{Put::New, -1, 1}));
        QCOMPARE(put(rows, {0}), (Put{Put::New, -1, 4}));
        QCOMPARE(put({}, {5}), (Put{Put::New, -1, 0}));
    }

    // One that a page has goes after the one before it there, also among those
    // of its time.
    void aPageKeepsItsOrder()
    {
        const QList<rows::Row> rows = these({9000, 5000, 5000, 1000});
        const auto paged = [&rows](const QString &after, qint64 time) { return rows::put(rows, "new", {time, 0}, {}, {true, after}); };
        QCOMPARE(paged({}, 5000), (Put{Put::New, -1, 3}));
        QCOMPARE(paged("3", 5000), (Put{Put::New, -1, 3}));
        QCOMPARE(paged("2", 5000), (Put{Put::New, -1, 2}));
        QCOMPARE(paged("3", 9500), (Put{Put::New, -1, 0}));
    }

    void amongThoseOfOneTimeTheNumberCounts()
    {
        const QList<rows::Row> rows{{"c", {5000, 30}}, {"a", {5000, 10}}, {"old", {1000, 90}}};
        QCOMPARE(rows::put(rows, "b", {5000, 20}, {}, {}), (Put{Put::New, -1, 1}));
        QCOMPARE(rows::put(rows, "d", {5000, 40}, {}, {}), (Put{Put::New, -1, 0}));
        QCOMPARE(rows::put(rows, "z", {5000, 5}, {}, {}), (Put{Put::New, -1, 2}));
        // Known already, and its network gave it a number only now.
        QCOMPARE(rows::put(rows, "a", {5000, 40}, {}, {}), (Put{Put::Moves, 1, 0}));
    }

    void changedTimeMovesRow()
    {
        const QList<rows::Row> rows = these({9000, 7000, 5000});
        QCOMPARE(rows::put(rows, "1", {7000, 0}, {}, {}), (Put{Put::Stays, 1, 1}));
        QCOMPARE(rows::put(rows, "1", {8000, 0}, {}, {}), (Put{Put::Stays, 1, 1}));
        QCOMPARE(rows::put(rows, "1", {9500, 0}, {}, {}), (Put{Put::Moves, 1, 0}));
        QCOMPARE(rows::put(rows, "0", {4000, 0}, {}, {}), (Put{Put::Moves, 0, 2}));
    }

    void aSentMessageTakesTheRowOfThePendingOne()
    {
        const QList<rows::Row> rows{{"local-1", {9000, 0}}, {"m", {7000, 0}}};
        // At its place, and where the server says that it is another one.
        QCOMPARE(rows::put(rows, "$sent", {9100, 0}, "local-1", {}), (Put{Put::Stays, 0, 0}));
        QCOMPARE(rows::put(rows, "$sent", {6000, 0}, "local-1", {}), (Put{Put::Moves, 0, 1}));
    }

    void aSentMessageThatIsThereAlreadyKeepsItsOwnRow()
    {
        const QList<rows::Row> rows{{"local-1", {9000, 0}}, {"$sent", {8000, 0}}};
        QCOMPARE(rows::put(rows, "$sent", {8000, 0}, "local-1", {}), (Put{Put::Stays, 1, 1}));
    }

    void aMessageFarBackIsLookedForPageByPage()
    {
        using Source = Paging::Source;
        Hunt hunt("old");
        QCOMPARE(hunt.step(false, Source::Store), Hunt::Ask);
        QCOMPARE(hunt.step(false, Source::Network), Hunt::Ask);
        QCOMPARE(hunt.step(false, Source::Store), Hunt::Ask);
        QCOMPARE(hunt.step(true, Source::Store), Hunt::Show);
        // One that is loaded needs no page at all.
        QCOMPARE(Hunt("here").step(true, Source::None), Hunt::Show);
    }

    void itGivesUpAtTheEndOfTheHistoryAndAfterTwentyPages()
    {
        using Source = Paging::Source;
        QCOMPARE(Hunt("lost").step(false, Source::None), Hunt::GiveUp);
        Hunt hunt("lost");
        for (int page = 0; page < 20; ++page)
            QCOMPARE(hunt.step(false, Source::Store), Hunt::Ask);
        QCOMPARE(hunt.step(false, Source::Store), Hunt::GiveUp);
    }

    // What the network gave is in the store then: reading it from there is no
    // page more.
    void aPageOfTheNetworkCountsOnce()
    {
        using Source = Paging::Source;
        Hunt hunt("lost");
        int asked = 0;
        for (bool store = false; hunt.step(false, store ? Source::Store : Source::Network) == Hunt::Ask; store = !store)
            asked += !store;
        QCOMPARE(asked, 20);
    }

    void aPageGoesOnBeforeTheLastMessageReceived()
    {
        Back back;
        QCOMPARE(back.ask(), (Back::From{std::nullopt, {}}));
        // Not twice at once.
        QVERIFY(back.asking() && !back.ask());
        back.took(Back::From{5000, "b"}, true);
        QCOMPARE(back.ask(), (Back::From{5000, "b"}));
        // One that did not come is asked for again.
        back.failed();
        QCOMPARE(back.ask(), (Back::From{5000, "b"}));
        back.took(Back::From{4000, "a"}, false);
        QVERIFY(back.ended() && !back.ask());
        QCOMPARE(Back(7000, "c").ask(), (Back::From{7000, "c"}));
    }

    void itEndsWithAnEmptyPageWhateverTheServiceSays()
    {
        Back back;
        QVERIFY(back.ask());
        back.took({}, true);
        QVERIFY(back.ended() && !back.ask());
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
