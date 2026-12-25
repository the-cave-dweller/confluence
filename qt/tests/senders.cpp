// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#include "Senders.h"

#include "Messages.h"
#include "Tests.h"

#include <QJsonArray>
#include <algorithm>
#include <array>

using senders::Place;

// Which bubbles belong together, and the colour of each person. The cases are
// those of the GTK interface, by the same names.
class SendersTest : public QObject
{
    Q_OBJECT
    static constexpr qint64 MINUTE = 60 * 1000;

    static QJsonObject text(const QString &sender, qint64 time)
    {
        return {{"sender", sender}, {"ts", time}, {"content", QJsonObject{{"type", "text"}, {"body", "x"}}}};
    }
    static QJsonObject part(const QString &sender, qint64 time, const QString &album)
    {
        QJsonObject message = text(sender, time);
        message["album"] = album;
        message["content"] = QJsonObject{{"type", "media"}, {"kind", "image"}};
        return message;
    }
    // Of each bubble, in the order they were sent. A conversation has the
    // newest first. `strip`: the message with the line over it that says where
    // the new ones begin.
    static QString places(const QList<QJsonObject> &messages, int strip = -1)
    {
        const int count = int(messages.size());
        const auto at = [&](int row) -> const QJsonObject & { return messages[count - 1 - row]; };
        QStringList out;
        for (int row = count - 1; row >= 0;) {
            const album::Run run = album::around(row, count, at);
            out.append(senders::name(senders::placeOf(run, count, at, strip < 0 ? -1 : count - 1 - strip)));
            row = run.first - 1;
        }
        return out.join(' ');
    }
    // Where some day begins, wherever this runs.
    static qint64 midnight()
    {
        return QDate(2026, 3, 11).startOfDay().toMSecsSinceEpoch();
    }
    static qint64 noon() { return midnight() + 12 * 60 * MINUTE; }

private Q_SLOTS:
    void whatOnePersonSendsInARowBelongsTogether()
    {
        const qint64 t = noon();
        QCOMPARE(places({}), "");
        QCOMPARE(places({text("ana", t)}), "single");
        QCOMPARE(places({text("ana", t), text("ana", t + MINUTE)}), "first last");
        QCOMPARE(places({text("ana", t), text("ana", t), text("ana", t + MINUTE), text("ana", t + 5 * MINUTE)}), "first middle middle last");
        QVERIFY(senders::ends(Place::Single) && senders::ends(Place::Last));
        QVERIFY(!senders::ends(Place::First) && !senders::ends(Place::Middle));
        QVERIFY(senders::begins(Place::Single) && senders::begins(Place::First));
        QVERIFY(!senders::begins(Place::Middle) && !senders::begins(Place::Last));
    }

    void theFirstNewMessageBeginsAGroup()
    {
        const qint64 t = noon();
        const QList<QJsonObject> all{text("ana", t), text("ana", t), text("ana", t), text("ana", t)};
        QCOMPARE(places(all), "first middle middle last");
        QCOMPARE(places(all, 0), "first middle middle last");
        QCOMPARE(places(all, 1), "single first middle last");
        QCOMPARE(places(all, 2), "first last first last");
        QCOMPARE(places(all, 3), "first middle last single");
        // Over an album it stands over all of it.
        const QList<QJsonObject> album{text("ana", t), part("ana", t, "a"), part("ana", t, "a"), text("ana", t)};
        QCOMPARE(places(album), "first middle last");
        QCOMPARE(places(album, 1), "single first last");
    }

    void theLastOfAGroupTellsTheTime()
    {
        using senders::Shows;
        for (const Place place : {Place::Single, Place::Last})
            QCOMPARE(senders::shows(place, false, "sent", "sent"), (Shows{true, true}));
        for (const Place place : {Place::First, Place::Middle}) {
            QCOMPARE(senders::shows(place, false, "read", "read"), (Shows{false, false}));
            // Something else became of it than of the last one.
            QCOMPARE(senders::shows(place, false, "read", "delivered"), (Shows{false, true}));
            QCOMPARE(senders::shows(place, false, "pending", "sent"), (Shows{false, true}));
            // One that did not leave always says so.
            QCOMPARE(senders::shows(place, false, "failed", "failed"), (Shows{false, true}));
            QCOMPARE(senders::shows(place, true, "read", "read"), (Shows{true, true}));
        }
    }

    void theLastOfAGroupIsFound()
    {
        const qint64 t = noon();
        // The newest first.
        const QList<QJsonObject> all{text("ana", t), part("ana", t, "a"), part("ana", t, "a"), text("ana", t), text("luis", t)};
        const auto at = [&](int row) -> const QJsonObject & { return all[row]; };
        const auto last = [&](int row, int strip) { return senders::lastOf(album::around(row, 5, at), 5, at, strip); };
        QCOMPARE(last(3, -1), (album::Run{0, 0}));
        QCOMPARE(last(0, -1), (album::Run{0, 0}));
        QCOMPARE(last(4, -1), (album::Run{4, 4}));
        QCOMPARE(last(3, 0), (album::Run{1, 2}));
        QCOMPARE(last(3, 2), (album::Run{3, 3}));
    }

    void anotherSenderBeginsANewGroup()
    {
        const qint64 t = noon();
        QCOMPARE(places({text("ana", t), text("ana", t), text("luis", t), text("ana", t), text("ana", t)}), "first last single first last");
        // What is one's own is never with what somebody else sent, and is
        // together whatever it says of who sent it.
        const auto mine = [t](const char *sender) {
            QJsonObject message = text(sender, t);
            message["outgoing"] = true;
            return message;
        };
        QCOMPARE(places({text("ana", t), mine("ana"), mine(""), mine("me")}), "single first middle last");
    }

    void aPauseBeginsANewGroup()
    {
        const qint64 t = noon();
        QCOMPARE(places({text("ana", t), text("ana", t + 5 * MINUTE - 1)}), "first last");
        QCOMPARE(places({text("ana", t), text("ana", t + 5 * MINUTE)}), "single single");
        // It counts from one to the next, and not from the first.
        QCOMPARE(places({text("ana", t), text("ana", t + 4 * MINUTE), text("ana", t + 8 * MINUTE), text("ana", t + 12 * MINUTE)}), "first middle middle last");
    }

    void aNewDayBeginsANewGroup()
    {
        const qint64 day = midnight();
        QCOMPARE(places({text("ana", day - MINUTE), text("ana", day + MINUTE), text("ana", day + 2 * MINUTE)}), "single first last");
    }

    void aLineBetweenTwoBubblesSeparatesThem()
    {
        const qint64 t = noon();
        QJsonObject notice = text("ana", t);
        notice["content"] = QJsonObject{{"type", "notice"}, {"body", "Ana changed the group name"}};
        QCOMPARE(places({text("ana", t), text("ana", t), notice, text("ana", t), text("ana", t)}), "first last single first last");
        QCOMPARE(places({notice, notice}), "single single");
    }

    void anAlbumIsOneBubbleOfItsGroup()
    {
        const qint64 t = noon();
        // From its last picture to the next message there is less than from its
        // first one.
        QCOMPARE(places({text("ana", t), part("ana", t, "a"), part("ana", t + MINUTE, "a"), text("ana", t + 5 * MINUTE)}), "first middle last");
        QCOMPARE(places({part("ana", t, "a"), part("ana", t, "a"), part("luis", t, "b"), part("luis", t, "b")}), "single single");
    }

    void aSenderKeepsTheSameColourAndAllColoursAreUsed()
    {
        // The ways in which networks call people.
        const std::function<QString(int)> ways[] = {
            [](int n) { return QString::number(5'000'000 + n); },
            [](int n) { return QStringLiteral("1555%1@s.whatsapp.net").arg(n * 37, 7, 10, QLatin1Char('0')); },
            [](int n) { return QStringLiteral("@user%1:example.org").arg(n); },
        };
        for (const auto &way : ways) {
            std::array<int, senders::COLORS> count{};
            for (int n = 0; n < 800; ++n)
                ++count.at(size_t(senders::colorOf(way(n))));
            QVERIFY(*std::min_element(count.begin(), count.end()) > 50);
        }
        // The same in every version and in both interfaces.
        QCOMPARE(senders::colorOf(""), 5);
        QCOMPARE(senders::colorOf("a"), 5);
        QCOMPARE(senders::colorOf("mum"), 3);
        QCOMPARE(senders::colorOf("carlos"), 0);
    }
};

CONFLUENCE_TEST(SendersTest, "senders")
#include "senders.moc"
