// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#include "Choices.h"
#include "Tests.h"
#include "Texts.h"

// What there is to choose from, and what is asked first.
class ChoicesTest : public QObject
{
    Q_OBJECT
    static QList<int> values(const char *row, int now)
    {
        QList<int> out;
        for (const choices::Way &way : choices::of(row, now))
            out.append(way.value.toInt());
        return out;
    }
    static bool asks(const char *row, int now, int chosen) { return choices::question(row, now, chosen) != choices::Question{}; }

private Q_SLOTS:
    void daysChoicesRoundTrip()
    {
        QCOMPARE(values("storage.images_days", 0), QList<int>({0, 1, 3, 7, 30, 90}));
        QCOMPARE(values("storage.files_days", 7), QList<int>({0, 1, 3, 7, 30, 90}));
        // One that was set elsewhere is there, in its place.
        QCOMPARE(values("storage.voice_days", 14), QList<int>({0, 1, 3, 7, 14, 30, 90}));
        QCOMPARE(values("storage.voice_days", 365), QList<int>({0, 1, 3, 7, 30, 90, 365}));
        QCOMPARE(choices::daysName(0), text("Never"));
        QCOMPARE(choices::daysName(7), text("After 1 week"));
        QCOMPARE(choices::daysName(14), textWith("After {} days", "14"));
    }

    void ceilingChoicesRoundTrip()
    {
        QCOMPARE(values("storage.max_mb", 0), QList<int>({0, 500, 1024, 2048, 5120}));
        QCOMPARE(values("storage.max_mb", 1500), QList<int>({0, 500, 1024, 1500, 2048, 5120}));
        QCOMPARE(choices::ceilingName(0), text("No limit"));
        QCOMPARE(choices::ceilingName(500), "500 MB");
        QCOMPARE(choices::ceilingName(2048), "2 GB");
    }

    void limitChoicesRoundTrip()
    {
        QCOMPARE(values("auto_download.metered.max_mb", 2), QList<int>({1, 2, 5, 10, 25, 50, 100, 0}));
        QCOMPARE(values("auto_download.metered.max_mb", 0), QList<int>({1, 2, 5, 10, 25, 50, 100, 0}));
        QCOMPARE(values("auto_download.unmetered.max_mb", 30), QList<int>({1, 2, 5, 10, 25, 30, 50, 100, 0}));
        QCOMPARE(values("auto_download.unmetered.max_mb", 2000), QList<int>({1, 2, 5, 10, 25, 50, 100, 2000, 0}));
        QCOMPARE(choices::sizeName(25), "25 MB");
        QCOMPARE(choices::sizeName(0), text("No limit"));
    }

    void aChosenCameraKeepsItsPlaceWhenItIsGone()
    {
        using choices::Way;
        const auto camera = [](const char *id) { return Camera{id, QStringLiteral("The %1").arg(QLatin1String(id)), Camera::Back, {}, nullptr, false}; };
        const QList<Camera> there{camera("front"), camera("back")};
        const Way last{"last", text("Last used")}, gone{"usb.1", textWith("{} (not connected)", "usb.1")};
        const QList<Way> all{last, {"front", "The front"}, {"back", "The back"}};
        QCOMPARE(choices::cameras(there, "last"), all);
        QCOMPARE(choices::cameras(there, "back"), all);
        QCOMPARE(choices::cameras(there, "usb.1"), all + QList<Way>{gone});
        QCOMPARE(choices::cameras(QList<Camera>(), "usb.1"), QList<Way>({last, gone}));
        QCOMPARE(choices::cameras(QList<Camera>(), "last"), QList<Way>({last}));
        // Nobody chose one yet.
        QCOMPARE(choices::cameras(there, QJsonValue::Undefined), all);
        // Nothing is said of it before they were looked for.
        QCOMPARE(choices::cameras({}, "usb.1"), QList<Way>({last, {"usb.1", "…"}}));
        QCOMPARE(choices::cameras({}, "last"), QList<Way>({last}));
    }

    void theOthers()
    {
        const QList<choices::Way> groups = choices::of("notifications.groups", "all");
        QCOMPARE(groups.size(), 3);
        QCOMPARE(groups[1], (choices::Way{"mentions", text("Only mentions and replies")}));
        QCOMPARE(choices::of("composer.enter_sends", "auto"), QList<choices::Way>({{"auto", text("Automatic")}, {"on", text("Always")}, {"off", text("Never")}}));
        // Those are switches.
        QVERIFY(choices::of("storage.include_sent", true).isEmpty());
        QVERIFY(choices::of("notifications.enabled", true).isEmpty());
    }

    void aShorterPeriodAsksFirst()
    {
        QVERIFY(asks("storage.images_days", 0, 90));
        QVERIFY(asks("storage.images_days", 30, 7));
        QVERIFY(!asks("storage.images_days", 7, 7));
        QVERIFY(!asks("storage.images_days", 7, 30));
        QVERIFY(!asks("storage.images_days", 7, 0));
        const choices::Question question = choices::question("storage.voice_days", 0, 7);
        QCOMPARE(question.title, textWith("Delete files older than {} now and from now on?", text("1 week")));
        QVERIFY(question.text.startsWith(text("Voice messages and audio")));
        QVERIFY(question.text.contains(text("Messages stay. Files are downloaded again when you open them, if the network still has them.")));
    }

    void aNewOrLowerCeilingAsksFirst()
    {
        QVERIFY(asks("storage.max_mb", 0, 5120));
        QVERIFY(asks("storage.max_mb", 2048, 500));
        QVERIFY(!asks("storage.max_mb", 500, 2048));
        QVERIFY(!asks("storage.max_mb", 500, 0));
        QCOMPARE(choices::question("storage.max_mb", 0, 1024).title, textWith("Delete the oldest files now and from now on, to stay under {}?", "1 GB"));
    }

    // Nothing that is there leaves for it.
    void aSmallerDownloadAsksNothing()
    {
        QVERIFY(!asks("auto_download.metered.max_mb", 0, 1));
        QCOMPARE(choices::question("notifications.groups", "all", "none"), choices::Question{});
    }
};

CONFLUENCE_TEST(ChoicesTest, "choices")
#include "choices.moc"
