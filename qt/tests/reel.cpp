// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#include "Reel.h"

#include "Tests.h"

#include <QBuffer>
#include <QImageWriter>
#include <QQuickView>
#include <QSignalSpy>
#include <QTemporaryDir>
#include <QtEndian>
#include <numeric>

// How stickers play.
class ReelTest : public QObject
{
    Q_OBJECT
    QTemporaryDir folder_;

    static QByteArray number(quint32 value, int bytes)
    {
        const quint32 little = qToLittleEndian(value);
        return QByteArray(reinterpret_cast<const char *>(&little), bytes);
    }
    static QByteArray chunk(const char *name, const QByteArray &data) { return name + number(quint32(data.size()), 4) + data + QByteArray(data.size() % 2, '\0'); }
    // An animated WebP: each picture stays for as long as `times` says, and has
    // its number in its colour. Empty where nothing can write WebP.
    QString animated(const QString &name, QSize size, const QList<int> &times) const
    {
        QByteArray frames;
        for (int i = 0; i < times.size(); ++i) {
            QImage picture(size, QImage::Format_ARGB32);
            picture.fill(QColor(i % 256, 100, 200));
            QBuffer one;
            if (!QImageWriter(&one, "webp").write(picture))
                return {};
            // Behind the names of the file and its size: only the picture.
            QByteArray data = one.data().mid(12);
            if (data.startsWith("VP8X"))
                data = data.mid(18);
            frames += chunk("ANMF", QByteArray(6, '\0') + number(quint32(size.width()) - 1, 3) + number(quint32(size.height()) - 1, 3) + number(quint32(times[i]), 3) + number(2, 1) + data);
        }
        const QByteArray body = "WEBP" + chunk("VP8X", number(0x12, 4) + number(quint32(size.width()) - 1, 3) + number(quint32(size.height()) - 1, 3)) + chunk("ANIM", QByteArray(6, '\0')) + frames;
        QFile file(folder_.filePath(name));
        if (!file.open(QIODevice::WriteOnly) || file.write("RIFF" + number(quint32(body.size()), 4) + body) < 0)
            qFatal("the test cannot write");
        return file.fileName();
    }
    static QList<int> cut(const QList<int> &times)
    {
        Reel::Cut cut;
        for (const int stays : times)
            cut.add({}, stays);
        QList<int> out;
        for (const Reel::Shot &shot : cut.done())
            out.append(shot.stays);
        return out;
    }
    static int all(const QList<int> &times) { return std::accumulate(times.begin(), times.end(), 0); }

private Q_SLOTS:
    void slowOnesAreKeptAsTheyAre()
    {
        QCOMPARE(cut({}), QList<int>());
        QCOMPARE(cut({90}), QList<int>{90});
        QCOMPARE(cut({90, 40, 33, 500}), QList<int>({90, 40, 33, 500}));
        QCOMPARE(cut(QList<int>(90, 33)), QList<int>(90, 33));
    }

    void thirtyASecondAreShown_data()
    {
        QTest::addColumn<int>("stays");
        for (const int stays : {11, 16, 17, 20, 25, 30, 32})
            QTest::addRow("%d ms", stays) << stays;
    }
    void thirtyASecondAreShown()
    {
        QFETCH(int, stays);
        const QList<int> file(3000 / stays, stays), shown = cut(file);
        // It takes as long as it did.
        QCOMPARE(all(shown), all(file));
        QVERIFY2(shown.size() <= 91, qPrintable(QString::number(shown.size())));
        QVERIFY2(shown.size() >= 80, qPrintable(QString::number(shown.size())));
        QVERIFY(*std::min_element(shown.begin(), shown.end()) >= Reel::STEP_MS / 2);
    }

    void aLongOneHasFewerASecond()
    {
        for (const QList<int> &file : {QList<int>(300, 33), QList<int>(1000, 16), QList<int>(Reel::MOST + 1, 2000)}) {
            const QList<int> shown = cut(file);
            QCOMPARE(all(shown), all(file));
            QVERIFY(shown.size() <= Reel::MOST);
            QVERIFY(shown.size() > Reel::MOST / 3);
        }
        QCOMPARE(cut(QList<int>(Reel::MOST, 33)).size(), Reel::MOST);
    }

    void aLargeAndFastOneIsReadSmall()
    {
        const QString path = animated("large.webp", {512, 384}, QList<int>(48, 16));
        if (path.isEmpty())
            QSKIP("nothing here writes WebP");
        const QList<Reel::Shot> shots = Reel::read(path);
        QVERIFY(shots.size() > 20 && shots.size() <= 24);
        int time = 0, before = -1;
        for (const Reel::Shot &shot : shots) {
            QCOMPARE(shot.picture.size(), QSize(192, 144));
            // The one that the file has at that time.
            const int number = shot.picture.pixelColor(90, 70).red();
            QVERIFY2(std::abs(number - time / 16) <= 2 && number > before, qPrintable(QStringLiteral("%1 at %2").arg(number).arg(time)));
            before = number;
            time += shot.stays;
        }
        QCOMPARE(time, 48 * 16);
        // A small one stays as it is.
        const QList<Reel::Shot> small = Reel::read(animated("small.webp", {160, 100}, {90, 90, 0}));
        QCOMPARE(small.size(), 3);
        QCOMPARE(small[0].picture.size(), QSize(160, 100));
        QCOMPARE(small[1].stays, 90);
        // No time at all is a tenth of a second.
        QCOMPARE(small[2].stays, 100);
        // Whoever does not want it any more does not wait for all of it.
        int asked = 0;
        QCOMPARE(Reel::read(path, [&asked] { return ++asked > 5; }).size(), 2);
        QCOMPARE(Reel::read("/nowhere").size(), 0);
    }

    void copiesShareTheirPictures()
    {
        const QString path = animated("shared.webp", {300, 300}, QList<int>(6, 40));
        if (path.isEmpty())
            QSKIP("nothing here writes WebP");
        std::weak_ptr<Reel> kept;
        {
            const std::shared_ptr<Reel> one = Reel::of(path);
            const std::shared_ptr<Reel> other = Reel::of(path);
            QCOMPARE(one, other);
            QTRY_COMPARE(one->shots().size(), 6);
            kept = one;
        }
        // They go with the last one that plays.
        QVERIFY(kept.expired());
        // One that is let go before it was read says nothing.
        Reel::of(path).reset();
        QTest::qWait(50);
    }

    void itPlaysAtItsSpeed()
    {
        const QString path = animated("played.webp", {512, 512}, QList<int>(24, 16));
        if (path.isEmpty())
            QSKIP("nothing here writes WebP");
        QQuickView window;
        window.resize(200, 200);
        ReelItem item(window.contentItem());
        item.setSize({130, 130});
        QSignalSpy shown(&item, &ReelItem::shotChanged), turned(&item, &ReelItem::turned);
        window.show();
        QVERIFY(!item.drawn());
        item.setPath(path);
        QTRY_VERIFY(item.drawn());
        QCOMPARE(item.frame(), QSize(192, 192));
        shown.clear();
        QElapsedTimer clock;
        clock.start();
        QTRY_COMPARE(turned.size(), 4);
        const qint64 took = clock.elapsed();
        // Four times 384 ms, and no more than thirty a second.
        QVERIFY2(std::abs(took - 4 * 384) < 150, qPrintable(QString::number(took)));
        QVERIFY2(shown.size() <= took * 31 / 1000 + 2, qPrintable(QString::number(shown.size())));
        // It lets go of them, and takes another one.
        item.setPath({});
        QVERIFY(!item.drawn());
        QCOMPARE(item.frame(), QSize());
        item.setPath("/nowhere");
        QTest::qWait(50);
        QVERIFY(!item.drawn());
    }
};

CONFLUENCE_TEST(ReelTest, "reel")
#include "reel.moc"
