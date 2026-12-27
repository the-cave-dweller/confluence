// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#include "Playhead.h"

#include "Tests.h"

// Where a sound is between two reports of the player.
class PlayheadTest : public QObject
{
    Q_OBJECT
    // Of ten seconds, reported at the fourth.
    static Playhead at(double since, double rate = 1, bool playing = true) { return {4000, 10000, since, rate, playing}; }

private Q_SLOTS:
    void itGoesOnFromTheLastReport()
    {
        QCOMPARE(at(0).fraction(), 0.4);
        QCOMPARE(at(250).fraction(), 0.425);
        QCOMPARE(at(250, 2).fraction(), 0.45);
        // What rests stays where it is.
        QCOMPARE(at(250, 1, false).fraction(), 0.4);
        // A player that says nothing any more does not play.
        QCOMPARE(at(60000).fraction(), 0.45);
        QCOMPARE((Playhead{9900, 10000, 400, 1, true}).fraction(), 1.0);
        QCOMPARE((Playhead{100, 0, 400, 1, true}).fraction(), 0.0);
    }

    void aReportALittleBehindDoesNotTakeItBack()
    {
        QCOMPARE(at(0).after(0.41), 0.41);
        QCOMPARE(at(0).after(0.39), 0.4);
        // Somebody went back.
        QCOMPARE(at(0).after(0.5), 0.4);
        QCOMPARE(at(0).after(0.4), 0.4);
    }

    void aLineIsDrawnAgainForEachHalfPixel()
    {
        // 240 pixels: half of one is a part of 480.
        QVERIFY(!Playhead::isDue(0, 0.4 / 240, 240, 100));
        QVERIFY(Playhead::isDue(0, 0.6 / 240, 240, 100));
        // At most thirty times a second, and at least five.
        QVERIFY(!Playhead::isDue(0, 0.1, 240, 20));
        QVERIFY(Playhead::isDue(0, 0.1 / 240, 240, 200));
        // Not when there is nothing else to show.
        QVERIFY(!Playhead::isDue(0.3, 0.3, 240, 1000));
        QVERIFY(Playhead::isDue(0.3, 0.1, 240, 40));
    }
};

CONFLUENCE_TEST(PlayheadTest, "playhead")
#include "playhead.moc"
