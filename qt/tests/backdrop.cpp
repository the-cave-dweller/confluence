// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#include "Backdrop.h"

#include "Items.h"
#include "Tests.h"

#include <QPainter>
#include <algorithm>

// The pattern behind a conversation, and the tail of a bubble. The cases are
// those of the GTK interface, by the same names.
class BackdropTest : public QObject
{
    Q_OBJECT
    static int ink(const QImage &image, int x, int y) { return qAlpha(image.pixel(x, y)); }
    static int most(const QImage &image)
    {
        int most = 0;
        for (int y = 0; y < image.height(); ++y)
            for (int x = 0; x < image.width(); ++x)
                most = std::max(most, ink(image, x, y));
        return most;
    }

private Q_SLOTS:
    void everyDrawingStaysInItsPlace()
    {
        QCOMPARE(backdrop::drawings().size(), 20);
        for (const QString &drawing : backdrop::drawings()) {
            const QStringList words = drawing.split(' ', Qt::SkipEmptyParts);
            for (qsizetype at = 0; at < words.size();) {
                const QString word = words[at++];
                const int wants = word == "M" || word == "L" ? 2 : word == "C" ? 6 : word == "O" ? 3 : word == "Z" ? 0 : -1;
                QVERIFY2(wants >= 0, qPrintable(word + " in " + drawing));
                QList<double> n;
                for (bool number = true; at < words.size();) {
                    const double value = words[at].toDouble(&number);
                    if (!number)
                        break;
                    n.append(value);
                    ++at;
                }
                QCOMPARE(n.size(), wants);
                if (n.isEmpty())
                    continue;
                // The points that pull a curve may lie outside of it.
                const double far = word == "O" ? std::max(std::abs(n[0]), std::abs(n[1])) + n[2] : std::max(std::abs(n[wants - 2]), std::abs(n[wants - 1]));
                QVERIFY2(far <= 16, qPrintable(word + " in " + drawing));
            }
        }
    }

    void aTileIsFaintAndGoesOnInTheNextOne()
    {
        for (const auto &[name, high] : {std::pair("dots", 16), std::pair("doodles", 13)}) {
            for (const bool onDark : {true, false}) {
                const int side = 2 * backdrop::side(name);
                const QImage tile = backdrop::tile(name, onDark, side);
                QCOMPARE(tile.size(), QSize(side, side));
                int there = 0;
                for (int y = 0; y < side; ++y)
                    for (int x = 0; x < side; ++x) {
                        there += ink(tile, x, y) > 0;
                        // White on what is dark, black on what is light.
                        if (ink(tile, x, y) >= 10)
                            QCOMPARE(tile.pixelColor(x, y).lightness() > 128, onDark);
                    }
                QVERIFY2(there > 0 && there < side * side / 4, name);
                QVERIFY2(most(tile) >= 10 && most(tile) <= high, name);
            }
        }
        // A line that is cut at one side is there at the other, as far as it
        // goes: nothing begins at an edge.
        const QImage tile = backdrop::tile("doodles", false, 480);
        const int last = tile.width() - 1;
        int cut = 0;
        for (int y = 0; y < tile.height(); ++y) {
            cut += ink(tile, 0, y) >= 12 || ink(tile, last, y) >= 12;
            if (ink(tile, 0, y) >= 12)
                QVERIFY(ink(tile, last, y) > 0 || ink(tile, 1, y) > 0);
        }
        QVERIFY(cut > 0);
        // Neither above nor below is anything cut.
        for (int x = 0; x < tile.width(); ++x)
            QVERIFY(ink(tile, x, 0) == 0 && ink(tile, x, last) == 0);
        QCOMPARE(most(backdrop::tile("none", false, 44)), 0);
    }

    void aPatternNotKnownIsTheUsualOne()
    {
        QCOMPARE(backdrop::named("none"), "none");
        QCOMPARE(backdrop::named("doodles"), "doodles");
        for (const char *name : {"dots", "stripes", ""})
            QCOMPARE(backdrop::named(name), "dots");
    }

    // Each is drawn for the ground it stands on, with as many pixels as the
    // screen has for it, and never with less than its own.
    void eachTileHasAnAddressOfItsOwn()
    {
        QSet<QString> all;
        for (const char *name : {"dots", "doodles"})
            for (const bool onDark : {true, false})
                all.insert(backdrop::address(name, onDark));
        QCOMPARE(all.size(), 4);
        PatternProvider provider;
        const auto drawn = [&](const char *name, bool onDark, int side) {
            QSize size;
            const QImage image = provider.requestImage(backdrop::address(name, onDark).remove("image://pattern/"), &size, {side, side});
            return size == image.size() ? image : QImage();
        };
        QCOMPARE(drawn("dots", true, 66), backdrop::tile("dots", true, 66));
        QCOMPARE(drawn("dots", false, 66), backdrop::tile("dots", false, 66));
        QCOMPARE(drawn("doodles", false, 0).width(), backdrop::DOODLES);
    }

    void aTailBeginsAtItsBubbleAndPointsAway()
    {
        // How much of each column is filled.
        const auto columns = [](bool mine) {
            QImage image(TailItem::WIDTH, TailItem::HEIGHT, QImage::Format_ARGB32_Premultiplied);
            image.fill(Qt::transparent);
            QPainter painter(&image);
            painter.setRenderHint(QPainter::Antialiasing);
            painter.fillPath(TailItem::shape(mine), Qt::black);
            painter.end();
            QList<int> out(image.width());
            for (int x = 0; x < image.width(); ++x)
                for (int y = 0; y < image.height(); ++y)
                    out[x] += ink(image, x, y);
            return out;
        };
        const QList<int> theirs = columns(false);
        QVERIFY(std::is_sorted(theirs.begin(), theirs.end()) && theirs.first() < theirs.last());
        QList<int> mine = columns(true);
        std::reverse(mine.begin(), mine.end());
        for (qsizetype x = 0; x < mine.size(); ++x)
            QVERIFY(std::abs(mine[x] - theirs[x]) < 40);
    }
};

CONFLUENCE_TEST(BackdropTest, "backdrop")
#include "backdrop.moc"
