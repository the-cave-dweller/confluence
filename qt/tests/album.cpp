// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#include "Album.h"

#include "Tests.h"

#include <QJsonArray>
#include <QSet>

using album::Cell;

class AlbumTest : public QObject
{
    Q_OBJECT
    static QJsonObject text(const QString &id, const QString &sender, qint64 time)
    {
        return {{"id", id}, {"sender", sender}, {"ts", time}, {"content", QJsonObject{{"type", "text"}, {"body", "x"}}}};
    }
    static QJsonObject part(const QString &id, const QString &sender, qint64 time, const QString &album, const QString &kind = QStringLiteral("image"))
    {
        QJsonObject message = text(id, sender, time);
        message["album"] = album;
        message["content"] = QJsonObject{{"type", "media"}, {"kind", kind}};
        return message;
    }
    static QJsonObject with(QJsonObject message, const QString &name, const QJsonValue &value)
    {
        message[name] = value;
        return message;
    }
    static QJsonObject captioned(QJsonObject message, const QString &caption)
    {
        QJsonObject content = message["content"].toObject();
        content["caption"] = caption;
        return with(message, "content", content);
    }
    // As a conversation asks: its rows have the newest first.
    static album::Run around(const QList<QJsonObject> &messages, int at)
    {
        const int count = int(messages.size());
        const album::Run run = album::around(count - 1 - at, count, [&](int row) -> const QJsonObject & { return messages[count - 1 - row]; });
        return {count - 1 - run.last, count - 1 - run.first};
    }
    // Those that share a bubble, in their order, as the ids in them.
    static QStringList ids(const QList<QJsonObject> &messages)
    {
        QStringList out;
        for (int at = 0; at < messages.size();) {
            const album::Run run = around(messages, at);
            QStringList of;
            for (; at <= run.last; ++at)
                of.append(messages[at]["id"].toString());
            out.append(of.join(' '));
        }
        return out;
    }
    static QJsonObject gave(const QString &emoji, int count, bool mine) { return {{"emoji", emoji}, {"count", count}, {"mine", mine}}; }

private Q_SLOTS:
    void neighboursOfOneAlbumShareABubble()
    {
        QCOMPARE(ids({}), QStringList());
        const QList<QJsonObject> list{text("t", "ana", 1), part("a1", "ana", 2, "a"), part("a2", "ana", 3, "a"), part("b1", "ana", 4, "b"), part("b2", "ana", 5, "b"),
            part("b3", "ana", 6, "b"), text("u", "ana", 7)};
        QCOMPARE(ids(list), QStringList({"t", "a1 a2", "b1 b2 b3", "u"}));
        // One alone is a message like any other.
        QCOMPARE(ids(list.mid(2, 2)), QStringList({"a2", "b1"}));
    }

    void aMessageBetweenTwoPartsSeparatesThem()
    {
        QCOMPARE(ids({part("a1", "ana", 1, "a"), part("a2", "ana", 2, "a"), text("x", "leo", 3), part("a3", "ana", 4, "a")}), QStringList({"a1 a2", "x", "a3"}));
        // Another one may give its album the same name.
        QCOMPARE(ids({part("a1", "ana", 1, "a"), part("x1", "leo", 2, "a"), part("x2", "leo", 3, "a")}), QStringList({"a1", "x1 x2"}));
        QCOMPARE(ids({part("a1", "ana", 1, "a"), with(part("a2", "ana", 2, "a"), "outgoing", true)}), QStringList({"a1", "a2"}));
    }

    void whatIsNoFileIsNoPart()
    {
        const QJsonObject deleted = with(part("a2", "ana", 2, "a"), "content", QJsonObject{{"type", "deleted"}});
        QCOMPARE(ids({part("a1", "ana", 1, "a"), deleted, part("a3", "ana", 3, "a")}), QStringList({"a1", "a2", "a3"}));
        QCOMPARE(ids({part("s1", "ana", 2, "a", "sticker"), part("s2", "ana", 2, "a", "sticker")}), QStringList({"s1", "s2"}));
        // An album without a name is none.
        QCOMPARE(ids({part("a1", "ana", 1, ""), part("a2", "ana", 1, "")}), QStringList({"a1", "a2"}));
        QCOMPARE(ids({with(part("a1", "ana", 1, ""), "album", QJsonValue()), with(part("a2", "ana", 1, ""), "album", QJsonValue())}), QStringList({"a1", "a2"}));
    }

    void aNewDayBeginsANewBubble()
    {
        const qint64 day = 24 * 60 * 60 * 1000;
        QCOMPARE(ids({part("a1", "ana", day, "a"), part("a2", "ana", 3 * day, "a")}), QStringList({"a1", "a2"}));
    }

    void anAlbumCutByTheEdgeOfAPageIsWholeWithTheNextOne()
    {
        QList<QJsonObject> store;
        for (int n = 0; n < 5; ++n)
            store.append(part(QStringLiteral("a%1").arg(n), "ana", 10, "a"));
        QCOMPARE(ids(store.mid(2)), QStringList("a2 a3 a4"));
        QCOMPARE(ids(store), QStringList("a0 a1 a2 a3 a4"));
    }

    void aPartThatArrivesLaterJoinsInPlace()
    {
        QList<QJsonObject> list{part("a1", "ana", 1, "a"), part("a3", "ana", 3, "a"), text("t", "leo", 4)};
        QCOMPARE(ids(list), QStringList({"a1 a3", "t"}));
        list.insert(1, part("a2", "ana", 2, "a"));
        QCOMPARE(ids(list), QStringList({"a1 a2 a3", "t"}));
        // Before all of them: the bubble goes to its row.
        list.prepend(part("a0", "ana", 0, "a"));
        QCOMPARE(ids(list), QStringList({"a0 a1 a2 a3", "t"}));
        list.removeAt(1);
        QCOMPARE(ids(list), QStringList({"a0 a2 a3", "t"}));
    }

    void aPartLeadsToTheRowOfItsAlbum()
    {
        const QList<QJsonObject> list{text("t", "ana", 1), part("a1", "ana", 2, "a"), part("a2", "ana", 3, "a"), part("a3", "ana", 4, "a"), part("b1", "ana", 5, "b"), text("u", "leo", 6)};
        QList<int> first;
        for (int at = 0; at < list.size(); ++at)
            first.append(around(list, at).first);
        QCOMPARE(first, QList<int>({0, 1, 1, 1, 4, 5}));
        QCOMPARE(around(list, 2), (album::Run{1, 3}));
        QCOMPARE(around(list, 2).size(), 3);
    }

    void theTickIsThatOfThePartThatGotLeast()
    {
        const auto says = [](const QStringList &all) {
            QList<QJsonObject> parts;
            for (const QString &status : all)
                parts.append(QJsonObject{{"status", status}});
            return album::worst(parts);
        };
        QCOMPARE(says({"read", "read"}), "read");
        QCOMPARE(says({"read", "delivered", "read"}), "delivered");
        QCOMPARE(says({"sent", "delivered"}), "sent");
        QCOMPARE(says({"read", "pending", "sent"}), "pending");
        QCOMPARE(says({"pending", "sent", "failed", "read"}), "failed");
        QCOMPARE(album::worst({QJsonObject(), QJsonObject()}), "");
    }

    void anAlbumIsToldOfAsOneMessage()
    {
        const QJsonObject one = with(captioned(part("a1", "ana", 1000, "a"), ""), "reactions", QJsonArray{gave("👍", 2, false), gave("😮", 1, false)});
        QJsonObject two = with(captioned(part("a2", "ana", 2000, "a"), "The lake"), "reactions", QJsonArray{gave("❤️", 1, false), gave("👍", 1, true)});
        two["reply_to"] = "q";
        two["reply"] = QJsonObject{{"text", "How was it?"}};
        const QJsonObject three = with(captioned(part("a3", "ana", 3000, "a"), "Later"), "edited", true);
        const QJsonObject whole = album::together({one, two, three});
        QCOMPARE(whole["id"].toString(), "a1");
        QCOMPARE(whole["ts"].toInteger(), 3000);
        QVERIFY(whole["edited"].toBool());
        QCOMPARE(whole["content"]["caption"].toString(), "The lake");
        QCOMPARE(whole["content"]["kind"].toString(), "image");
        QCOMPARE(whole["reply_to"].toString(), "q");
        QCOMPARE(whole["reply"]["text"].toString(), "How was it?");
        QCOMPARE(whole["reactions"].toArray(), QJsonArray({gave("👍", 3, true), gave("😮", 1, false), gave("❤️", 1, false)}));
        // What it waits for is that of a part that waits.
        const QJsonObject waits{{"phase", "waiting"}, {"code", "offline"}};
        QCOMPARE(album::together({one, with(two, "send", waits), three})["send"].toObject(), waits);
        QVERIFY(album::together({with(one, "send", QJsonObject{{"phase", "queued"}}), three})["send"].toObject().isEmpty());
        // And why it was not sent, of the first that says so.
        const auto failed = [](const QJsonObject &part, const QString &error) { return with(with(with(part, "outgoing", true), "status", "failed"), "error", error); };
        QCOMPARE(album::together({failed(one, ""), with(two, "error", "not of one that failed"), failed(three, "Too large")})["error"].toString(), "Too large");
        QCOMPARE(album::together({}), QJsonObject());
    }

    void severalCaptionsGoEachWithItsFile()
    {
        const auto picture = [](const char *caption) { return captioned(part("p", "ana", 1, "a"), caption); };
        const auto file = [](const char *caption) { return captioned(part("f", "ana", 1, "a", "file"), caption); };
        // One is that of all of it, wherever it came with.
        QCOMPARE(album::captions({}, {file(""), file("Both")}), (album::Captions{{"", ""}, "Both"}));
        QCOMPARE(album::captions({picture("Here")}, {file("")}), (album::Captions{{""}, "Here"}));
        QCOMPARE(album::captions({picture("")}, {}), (album::Captions{{}, ""}));
        QCOMPARE(album::captions({}, {file("One"), file(""), file("Two")}), (album::Captions{{"One", "", "Two"}, ""}));
        QCOMPARE(album::captions({picture("Here")}, {file("One")}), (album::Captions{{"One"}, "Here"}));
        // Those of the pictures are read where each is seen on its own.
        QCOMPARE(album::captions({picture("One"), picture("Two")}, {}), (album::Captions{{}, "One"}));
    }

    void aReactionIsTakenBackFromThePartThatHasIt()
    {
        const QList<QJsonObject> parts{part("a1", "ana", 1, "a"), with(part("a2", "ana", 1, "a"), "reactions", QJsonArray{gave("👍", 1, false)}),
            with(part("a3", "ana", 1, "a"), "reactions", QJsonArray{gave("👍", 1, true), gave("😮", 1, false)})};
        const auto of = [&](const char *emoji) { return album::reacted(parts, emoji)["id"].toString(); };
        QCOMPARE(of("👍"), "a3");
        QCOMPARE(of("😮"), "a3");
        QCOMPARE(of("🎉"), "");
        QCOMPARE(album::reacted(parts.first(2), "👍")["id"].toString(), "a2");
    }

    void thePicturesOfAnAlbumFillItAndNeverOverlap()
    {
        // Whether two places lie on each other or nearer than the gap.
        const auto touch = [](const Cell &a, const Cell &b) {
            return a.x < b.x + b.w + album::GAP && b.x < a.x + a.w + album::GAP && a.y < b.y + b.h + album::GAP && b.y < a.y + a.h + album::GAP;
        };
        for (const int width : {120, 173, 260, 320, 338, 700})
            for (int n = 1; n <= 8; ++n) {
                const QList<Cell> cells = album::layout(n, width, 320);
                const int tall = album::height(cells);
                const QByteArray where = QByteArray::number(n) + " in " + QByteArray::number(width);
                QCOMPARE(cells.size(), std::min(n, 6));
                bool left = false, right = false;
                int round = 0;
                for (int i = 0; i < cells.size(); ++i) {
                    const Cell &cell = cells[i];
                    QVERIFY2(cell.w > 0 && cell.h > 0 && cell.x >= 0 && cell.y >= 0, where);
                    for (int other = i + 1; other < cells.size(); ++other)
                        QVERIFY2(!touch(cell, cells[other]), where);
                    left |= cell.x == 0;
                    right |= cell.x + cell.w == width;
                    // Each corner of the whole is that of one picture.
                    const int corners = album::corners(cell, width, tall);
                    QVERIFY2((round & corners) == 0, where);
                    round |= corners;
                }
                QVERIFY2(left && right, where);
                QCOMPARE(round, int(album::Every));
                // Every line of it, from top to bottom, is taken from side to
                // side but for the gaps.
                for (int y = 0; y < tall; ++y) {
                    int taken = 0, across = 0;
                    for (const Cell &cell : cells)
                        if (y >= cell.y && y < cell.y + cell.h) {
                            taken += cell.w;
                            ++across;
                        }
                    // Beside the large one there is the gap between the two.
                    if (across == 0 || (n == 3 && across == 1))
                        continue;
                    QVERIFY2(taken + album::GAP * (across - 1) == width, where);
                }
            }
    }

    void theFormOfAnAlbumByHowManyThereAre()
    {
        QCOMPARE(album::layout(2, 260, 260), QList<Cell>({{0, 0, 129, 129}, {131, 0, 129, 129}}));
        QCOMPARE(album::layout(3, 260, 260), QList<Cell>({{0, 0, 173, 172}, {175, 0, 85, 85}, {175, 87, 85, 85}}));
        const auto rows = [](int n) {
            QMap<int, int> tops;
            for (const Cell &cell : album::layout(n, 260, 260))
                ++tops[cell.y];
            return tops.values();
        };
        QCOMPARE(rows(4), QList<int>({2, 2}));
        QCOMPARE(rows(5), QList<int>({2, 3}));
        QCOMPARE(rows(6), QList<int>({3, 3}));
        QCOMPARE(rows(7), QList<int>({3, 3}));
        QCOMPARE(rows(8), QList<int>({3, 3}));
        QVERIFY(album::layout(0, 260, 260).isEmpty());
        QCOMPARE(album::height({}), 0);
        // The last place tells of those that have none.
        const auto more = [](int n) {
            QList<int> out;
            for (const Cell &cell : album::layout(n, 260, 260))
                out.append(cell.more);
            return out;
        };
        QCOMPARE(more(6), QList<int>({0, 0, 0, 0, 0, 0}));
        QCOMPARE(more(7), QList<int>({0, 0, 0, 0, 0, 1}));
        QCOMPARE(more(8), QList<int>({0, 0, 0, 0, 0, 2}));
        // With more room than their own they grow wider, and not higher.
        QCOMPARE(album::height(album::layout(4, 700, 260)), album::height(album::layout(4, 260, 260)));
        QVERIFY(album::height(album::layout(4, 700, 320)) > album::height(album::layout(4, 700, 260)));
    }
};

CONFLUENCE_TEST(AlbumTest, "album")
#include "album.moc"
