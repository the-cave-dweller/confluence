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
    // newest first.
    static QString places(const QList<QJsonObject> &messages)
    {
        const int count = int(messages.size());
        const auto at = [&](int row) -> const QJsonObject & { return messages[count - 1 - row]; };
        QStringList out;
        for (int row = count - 1; row >= 0;) {
            const album::Run run = album::around(row, count, at);
            out.append(senders::name(senders::placeOf(run, count, at)));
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
