// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#include "Swipe.h"

#include "Tests.h"

// Where a finger goes that pulls a message, and how far the bubble goes with
// it. The cases are those of the GTK interface, by the same names.
class SwipeTest : public QObject
{
    Q_OBJECT

private Q_SLOTS:
    void onlyAFingerThatGoesToTheRightPulls()
    {
        for (const QPointF by : {QPointF(0, 0), QPointF(11, 0), QPointF(8, 8)})
            QCOMPARE(Swipe::aim(by.x(), by.y()), Swipe::Unclear);
        QCOMPARE(Swipe::aim(12, 0), Swipe::Pulls);
        QCOMPARE(Swipe::aim(30, -14), Swipe::Pulls);
        // It scrolls, or goes the other way.
        for (const QPointF by : {QPointF(0, 12), QPointF(20, 10), QPointF(20, -11), QPointF(-30, 0)})
            QCOMPARE(Swipe::aim(by.x(), by.y()), Swipe::Elsewhere);
    }

    void aBubbleGoesSoFarAndAnswersALittleBefore()
    {
        QCOMPARE(Swipe::follows(5), 0);
        QCOMPARE(Swipe::follows(Swipe::CLAIM), 0);
        QCOMPARE(Swipe::follows(32), 20);
        QCOMPARE(Swipe::follows(500), Swipe::LIMIT);
        // The finger went back past where it began.
        QCOMPARE(Swipe::follows(-40), 0);
        QVERIFY(!Swipe::answers(Swipe::follows(Swipe::CLAIM + Swipe::ANSWERS - 1)));
        QVERIFY(Swipe::answers(Swipe::follows(Swipe::CLAIM + Swipe::ANSWERS)) && Swipe::answers(Swipe::LIMIT));
        QCOMPARE(Swipe::part(Swipe::ANSWERS / 2), 0.5);
        QCOMPARE(Swipe::part(Swipe::LIMIT), 1);
    }
};

CONFLUENCE_TEST(SwipeTest, "swipe")
#include "swipe.moc"
