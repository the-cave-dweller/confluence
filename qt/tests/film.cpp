// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#include "Film.h"

#include "Tests.h"

#include <QSignalSpy>
#include <QTemporaryDir>
#include <QtEndian>

// What a video says when there is nothing to see, and when there is.
class FilmTest : public QObject
{
    Q_OBJECT
    QTemporaryDir folder_;

    // Ten pictures a second.
    static constexpr int LENGTH_MS = 5000, PICTURES = LENGTH_MS / 100, SIDE = 32;

    QString write(const QString &name, const QByteArray &bytes) const
    {
        QFile file(folder_.filePath(name));
        if (!file.open(QIODevice::WriteOnly) || file.write(bytes) != bytes.size())
            qFatal("the test cannot write");
        return file.fileName();
    }
    static QByteArray number(auto value)
    {
        value = qToLittleEndian(value);
        return QByteArray(reinterpret_cast<const char *>(&value), sizeof value);
    }
    static QByteArray numbers(std::initializer_list<quint32> values)
    {
        QByteArray out;
        for (const quint32 value : values)
            out += number(value);
        return out;
    }
    static QByteArray chunk(const char *name, const QByteArray &body) { return name + number(quint32(body.size())) + body; }

    // A video of plain colours in an AVI. `codec` is what it says of how its
    // pictures are written: four zeros are the points themselves. It can say
    // that it is longer than the pictures it has.
    static QByteArray film(const QByteArray &codec = QByteArray(4, '\0'), int there = PICTURES)
    {
        const quint32 size = SIDE * SIDE * 3;
        const QByteArray main = numbers({100'000, size * 10, 0, 0x10, PICTURES, 0, 1, size, SIDE, SIDE, 0, 0, 0, 0});
        const QByteArray stream = "vids" + codec + numbers({0, 0, 0, 1, 10, 0, PICTURES, size, 0, 0, 0, SIDE | SIDE << 16});
        const QByteArray format = numbers({40, SIDE, SIDE, 1 | 24 << 16}) + codec + numbers({size, 0, 0, 0, 0});
        QByteArray pictures = "movi", index;
        for (int i = 0; i < there; ++i) {
            index += "00db" + numbers({0x10, quint32(pictures.size()), size});
            pictures += chunk("00db", QByteArray(size, char(40 + 4 * i)));
        }
        const QByteArray header = "hdrl" + chunk("avih", main) + chunk("LIST", "strl" + chunk("strh", stream) + chunk("strf", format));
        return chunk("RIFF", "AVI " + chunk("LIST", header) + chunk("LIST", pictures) + chunk("idx1", index));
    }

private Q_SLOTS:
    void oneThatCannotBeReadSaysSo_data()
    {
        QTest::addColumn<QByteArray>("bytes");
        QTest::newRow("no video at all") << QByteArray("words\n");
        QTest::newRow("damaged") << QByteArray("\x1a\x45\xdf\xa3", 4) + QByteArray(4000, 'x');
        QTest::newRow("cut short") << film().left(100);
        QTest::newRow("empty") << QByteArray();
    }
    void oneThatCannotBeReadSaysSo()
    {
        QFETCH(QByteArray, bytes);
        FilmItem film;
        QSignalSpy trouble(&film, &FilmItem::troubleChanged);
        QCOMPARE(film.trouble(), FilmItem::Trouble::None);
        film.setPath(write("odd.webm", bytes));
        film.play();
        // No decoder would help.
        QTRY_COMPARE_WITH_TIMEOUT(film.trouble(), FilmItem::Trouble::Other, 10'000);
        QVERIFY(!film.drawn());
        QTRY_VERIFY(!film.playing());
        // Playing it again changes nothing.
        film.play();
        QVERIFY(!film.playing());
        // Another one starts without a complaint.
        trouble.clear();
        film.setPath({});
        QCOMPARE(trouble.size(), 1);
        QCOMPARE(film.trouble(), FilmItem::Trouble::None);
    }

    void oneWithoutADecoderSaysSo()
    {
        FilmItem film;
        film.setPath(write("unknown.avi", FilmTest::film("?!?!")));
        QTRY_COMPARE_WITH_TIMEOUT(film.length(), LENGTH_MS, 10'000);
        film.play();
        QTRY_COMPARE_WITH_TIMEOUT(film.trouble(), FilmItem::Trouble::Decoder, 10'000);
        QVERIFY(!film.drawn());
        // One that cannot be read is told apart also right after it.
        film.setPath(write("words.avi", "words\n"));
        film.play();
        QTRY_COMPARE_WITH_TIMEOUT(film.trouble(), FilmItem::Trouble::Other, 10'000);
    }

    void soundAloneIsNoVideo()
    {
        const QByteArray sound(16'000, '\0');
        const QByteArray format = number(quint16(1)) + number(quint16(1)) + numbers({8000, 16'000}) + number(quint16(2)) + number(quint16(16));
        FilmItem film;
        film.setPath(write("sound.wav", chunk("RIFF", "WAVE" + chunk("fmt ", format) + chunk("data", sound))));
        film.play();
        QTRY_COMPARE_WITH_TIMEOUT(film.trouble(), FilmItem::Trouble::Other, 10'000);
        QVERIFY(!film.drawn());
    }

    // What a jump leaves out is no time without a picture.
    void aJumpBeforeThereIsAPicture_data()
    {
        QTest::addColumn<bool>("started");
        QTest::newRow("while it waits") << false;
        QTest::newRow("as soon as it plays") << true;
    }
    void aJumpBeforeThereIsAPicture()
    {
        QFETCH(bool, started);
        FilmItem film;
        film.setPath(write("good.avi", FilmTest::film()));
        QTRY_COMPARE_WITH_TIMEOUT(film.length(), LENGTH_MS, 10'000);
        if (started)
            film.play();
        QVERIFY(!film.drawn());
        film.seek(3000);
        QCOMPARE(film.position(), 3000);
        QCOMPARE(film.trouble(), FilmItem::Trouble::None);
        QTest::qWait(200);
        QCOMPARE(film.playing(), started);
        film.play();
        QTRY_VERIFY(film.drawn());
        QVERIFY(film.position() >= 3000);
        QTRY_VERIFY_WITH_TIMEOUT(!film.playing(), 10'000);
        QCOMPARE(film.trouble(), FilmItem::Trouble::None);
    }

    void aJumpToTheEndIsNoFailure_data()
    {
        QTest::addColumn<int>("pictures");
        QTest::addColumn<int>("to");
        QTest::newRow("beyond it") << int(PICTURES) << LENGTH_MS + 1000;
        // As where the sound is longer.
        QTest::newRow("after the last picture") << PICTURES / 2 << LENGTH_MS - 1000;
    }
    void aJumpToTheEndIsNoFailure()
    {
        QFETCH(int, pictures);
        QFETCH(int, to);
        FilmItem film;
        film.setPath(write("good.avi", FilmTest::film(QByteArray(4, '\0'), pictures)));
        QTRY_COMPARE_WITH_TIMEOUT(film.length(), LENGTH_MS, 10'000);
        film.seek(to);
        film.play();
        QVERIFY(film.playing());
        QTRY_VERIFY_WITH_TIMEOUT(!film.playing(), 10'000);
        QCOMPARE(film.trouble(), FilmItem::Trouble::None);
        // From the start again.
        film.play();
        QTRY_VERIFY(film.drawn());
        QVERIFY(film.position() < 3000);
        QCOMPARE(film.trouble(), FilmItem::Trouble::None);
    }
};

CONFLUENCE_TEST(FilmTest, "film")
#include "film.moc"
