// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#include "SeekLine.h"

#include "Tests.h"

#include <QImage>
#include <QPainter>
#include <algorithm>

// The bars of a voice message.
class SeekLineTest : public QObject
{
    Q_OBJECT
    // One in black on white, as it is drawn.
    static QImage drawn(SeekLine &line, QSize size)
    {
        line.setSize(size);
        QImage out(size, QImage::Format_RGB32);
        out.fill(Qt::white);
        QPainter painter(&out);
        line.paint(&painter);
        return out;
    }
    static int dark(const QImage &image, int x, int y) { return 255 - qGray(image.pixel(x, y)); }

private Q_SLOTS:
    void barsFitTheWidth()
    {
        QCOMPARE(SeekLine::barCount(158), 32);
        QCOMPARE(SeekLine::barCount(240), 48);
        QCOMPARE(SeekLine::barCount(157), 31);
        QCOMPARE(SeekLine::barCount(0), 1);
        // Each is the loudest of what it covers.
        QList<int> samples;
        for (int i = 0; i < 64; ++i)
            samples.append(i % 2 ? i : 0);
        const QList<int> bars = SeekLine::bars(samples, 32);
        QCOMPARE(bars.size(), 32);
        for (int i = 0; i < 32; ++i)
            QCOMPARE(bars[i], 2 * i + 1);
        // No peak gets lost, however many bars there are, or few samples.
        for (int count = 1; count <= 80; ++count)
            for (int peak = 0; peak < 64; ++peak) {
                QList<int> one(64, 5);
                one[peak] = 90;
                const QList<int> out = SeekLine::bars(one, count);
                QCOMPARE(out.size(), count);
                QVERIFY(out.contains(90));
            }
        QCOMPARE(SeekLine::bars({7}, 3), QList<int>({7, 7, 7}));
        QCOMPARE(SeekLine::bars({}, 3), QList<int>());
    }

    void patternIsStablePerIdAndNotFlat()
    {
        QCOMPARE(SeekLine::pattern("m1"), SeekLine::pattern("m1"));
        QVERIFY(SeekLine::pattern("m1") != SeekLine::pattern("m2"));
        for (const char *id : {"", "m1", "$abc:example.org", "3EB0C767D26A8B7A6E", "ñ"}) {
            const QList<int> pattern = SeekLine::pattern(QString::fromUtf8(id));
            QCOMPARE(pattern.size(), 64);
            const auto [low, high] = std::minmax_element(pattern.begin(), pattern.end());
            QVERIFY(*low >= 10 && *high <= 80);
            QVERIFY2(*high - *low >= 20, id);
        }
    }

    void theBarUnderThePlayHeadFillsLittleByLittle()
    {
        QCOMPARE(SeekLine::played(0, 32, 0), 0.0);
        QCOMPARE(SeekLine::played(0, 32, 0.5 / 32), 0.5);
        QCOMPARE(SeekLine::played(3, 32, 4.0 / 32), 1.0);
        QCOMPARE(SeekLine::played(4, 32, 4.0 / 32), 0.0);
        QCOMPARE(SeekLine::played(31, 32, 1), 1.0);
    }

    void itIsDrawnAsLoudAsItIs()
    {
        SeekLine line;
        line.setProperty("color", QColor(Qt::black));
        line.setProperty("samples", QVariantList{100, 0});
        line.setProperty("progress", 0.5);
        // Two bars, the first one played.
        const QImage image = drawn(line, {8, 28});
        QCOMPARE(dark(image, 1, 14), 255);
        QVERIFY(dark(image, 1, 3) > 200);
        QCOMPARE(dark(image, 1, 0), 0);
        QCOMPARE(dark(image, 3, 14), 0);
        QVERIFY(std::abs(dark(image, 6, 14) - 89) <= 2);
        QCOMPARE(dark(image, 6, 10), 0);
    }

    // Of what is recorded there is a bar for each sample, the last one at the
    // right.
    void whatIsRecordedComesInAtTheRight()
    {
        QCOMPARE(SeekLine::latest({1, 2, 3}, 2), QList<int>({2, 3}));
        QCOMPARE(SeekLine::latest({1, 2, 3}, 9), QList<int>({1, 2, 3}));
        SeekLine line;
        line.setProperty("color", QColor(Qt::black));
        line.setProperty("live", true);
        line.setProperty("samples", QVariantList{100, 0});
        const QImage image = drawn(line, {18, 28});
        // Room for four, all of them in the whole colour.
        QCOMPARE(dark(image, 6, 14), 0);
        QCOMPARE(dark(image, 11, 14), 255);
        QVERIFY(dark(image, 11, 3) > 200);
        QCOMPARE(dark(image, 16, 14), 255);
        QCOMPARE(dark(image, 16, 10), 0);
        line.setProperty("samples", QVariantList{0, 0, 0, 0, 0, 100});
        QVERIFY(dark(drawn(line, {18, 28}), 16, 3) > 200);
        line.setProperty("samples", QVariantList());
        QCOMPARE(dark(drawn(line, {18, 28}), 16, 14), 0);
    }

    // The new one grows from the lowest while the row moves one step over.
    void aNewBarComesInWhileTheRowMovesOver()
    {
        SeekLine line;
        line.setProperty("color", QColor(Qt::black));
        line.setProperty("live", true);
        line.setProperty("samples", QVariantList{0, 100});
        // It is one step away: outside, and the one before it at the end.
        line.setProperty("lag", 1);
        QImage image = drawn(line, {18, 28});
        QCOMPARE(dark(image, 16, 14), 255);
        QCOMPARE(dark(image, 16, 4), 0);
        QCOMPARE(dark(image, 11, 14), 0);
        // Nearly there, and nearly as high as it will be.
        line.setProperty("lag", 0.2);
        image = drawn(line, {18, 28});
        QVERIFY(dark(image, 16, 6) > 200);
        QVERIFY(dark(image, 16, 2) < 50);
        QCOMPARE(dark(image, 12, 14), 255);
        line.setProperty("lag", 0);
        image = drawn(line, {18, 28});
        QVERIFY(dark(image, 16, 2) > 200);
        QCOMPARE(dark(image, 11, 14), 255);
        QCOMPARE(dark(image, 11, 4), 0);
    }

    void aPlaceOnItIsAPartOfTheLength()
    {
        SeekLine line;
        line.setSize({212, 28});
        QCOMPARE(line.partAt(-5), 0.0);
        QCOMPARE(line.partAt(106), 0.5);
        QCOMPARE(line.partAt(500), 1.0);
        // The knob stays inside.
        line.setProperty("plain", true);
        const qreal ends = SeekLine::INSET, way = 212 - 2 * ends;
        QCOMPARE(line.partAt(ends), 0.0);
        QCOMPARE(line.partAt(ends + way / 4), 0.25);
        QCOMPARE(line.partAt(212 - ends), 1.0);
        line.setProperty("color", QColor(Qt::black));
        line.setProperty("progress", 0.25);
        const int at = int(ends + way / 4);
        QCOMPARE(dark(drawn(line, {212, 28}), at, 9), 0);
        line.setProperty("knob", true);
        QCOMPARE(dark(drawn(line, {212, 28}), at, 10), 255);
        // Under a finger it is larger, and still inside at both ends.
        QCOMPARE(dark(drawn(line, {212, 28}), at, 7), 0);
        line.setProperty("swell", 1);
        QVERIFY(dark(drawn(line, {212, 28}), at, 7) > 200);
        line.setProperty("progress", 0);
        QVERIFY(dark(drawn(line, {212, 28}), 1, 14) > 200);
        line.setProperty("progress", 1);
        QVERIFY(dark(drawn(line, {212, 28}), 210, 14) > 200);
        line.setSize({0, 28});
        QCOMPARE(line.partAt(3), 0.0);
    }
};

CONFLUENCE_TEST(SeekLineTest, "seekline")
#include "seekline.moc"
