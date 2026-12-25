// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#include "Places.h"

#include "Tests.h"

using places::Facts;
using places::Mark;
using places::Says;
using enum Paging::Source;

// What a conversation shows around its messages. The cases are those of the
// GTK interface, by the same names.
class PlacesTest : public QObject
{
    Q_OBJECT

private Q_SLOTS:
    void aChatOpensWithAllThatIsNewAndALittleBefore()
    {
        for (const int few : {0, 4, 30})
            QCOMPARE(places::firstPage(few), Paging::PAGE);
        QCOMPARE(places::firstPage(50), 60);
        QCOMPARE(places::firstPage(5000), 200);
        QCOMPARE(places::firstPage(std::numeric_limits<int>::max()), 200);
    }

    void theFirstUnreadMessageIsCountedFromTheEnd()
    {
        // The newest first: two that are not read with one of my own in
        // between, and two that are.
        const QList<bool> received{true, false, true, true, false, true};
        QCOMPARE(places::unreadPlace(received, 1), Mark({0, 0}));
        QCOMPARE(places::unreadPlace(received, 2), Mark({2, 0}));
        QCOMPARE(places::unreadPlace(received, 4), Mark({5, 0}));
        // More than are loaded: the rest is further back.
        QCOMPARE(places::unreadPlace(received, 9), Mark({5, 5}));
        QCOMPARE(places::unreadPlace(received.first(5), 9), Mark({3, 6}));
        // Going on before the place that was found, with an older page.
        QCOMPARE(places::unreadPlace({true, true, true}, 2), Mark({1, 0}));
        for (const QList<bool> &none : {QList<bool>(), QList<bool>{false, false}})
            QVERIFY(!places::unreadPlace(none, 3));
        QVERIFY(!places::unreadPlace(received, 0));
    }

    void anEmptyListDoesNotAskWithoutEnd()
    {
        // The network always has more, and none of it is shown.
        Paging paging;
        paging.storeAnswered(true);
        int fruitless = 0;
        QList<Paging::Source> asked;
        while (places::goesOn(paging.source(), fruitless)) {
            asked.append(paging.source());
            if (paging.source() == Network) {
                paging.networkAnswered(true);
                ++fruitless;
            } else {
                paging.storeAnswered(false);
            }
            QVERIFY2(asked.size() < 20, "it asks without end");
        }
        QCOMPARE(asked, QList<Paging::Source>({Store, Network, Store, Network, Store}));
        // One that was emptied reads what the store still has, and no more.
        QVERIFY(places::goesOn(Store, places::FRUITLESS));
        QVERIFY(!places::goesOn(Network, places::FRUITLESS));
        QVERIFY(!places::goesOn(None, 0));
    }

    void loadingIsSaidWhenItTakesItsTime()
    {
        const Facts empty{.empty = true, .nearStart = true, .more = true};
        const auto after = [](qint64 ms, Facts facts) {
            facts.waits = ms;
            return places::says(facts);
        };
        QCOMPARE(after(0, empty), Says::Nothing);
        QCOMPARE(after(199, empty), Says::Nothing);
        QCOMPARE(after(200, empty), Says::Loading);
        // The one that failed stays until the next try takes its time as well.
        Facts failed = empty;
        failed.failed = true;
        QCOMPARE(places::says(failed), Says::Failed);
        QCOMPARE(after(10, failed), Says::Failed);
        QCOMPARE(after(300, failed), Says::Loading);
    }

    void aFailureIsSaidWhereTheOlderMessagesWouldComeIn()
    {
        QCOMPARE(places::says({.failed = true, .more = true}), Says::Nothing);
        QCOMPARE(places::says({.failed = true, .nearStart = true, .more = true}), Says::Failed);
        QCOMPARE(places::says({.empty = true, .failed = true, .more = true}), Says::Failed);
    }

    void aChatIsEmptyOnceNobodyHasAnythingOlder()
    {
        QCOMPARE(places::says({.empty = true, .nearStart = true}), Says::Empty);
        QCOMPARE(places::says({.empty = true, .nearStart = true, .more = true}), Says::Nothing);
        QCOMPARE(places::says({.empty = true, .waits = 0, .nearStart = true}), Says::Nothing);
        QCOMPARE(places::says({.nearStart = true}), Says::Nothing);
    }

    // What the network says of the chat does not count as unread.
    void whatIsReceivedIsWhatSomebodyWrote()
    {
        const auto of = [](bool outgoing, const char *type) { return places::isReceived({{"outgoing", outgoing}, {"content", QJsonObject{{"type", type}}}}); };
        QVERIFY(of(false, "text") && of(false, "media"));
        QVERIFY(!of(true, "text") && !of(false, "notice"));
    }
};

CONFLUENCE_TEST(PlacesTest, "places")
#include "places.moc"
