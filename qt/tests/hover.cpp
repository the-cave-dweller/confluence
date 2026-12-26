// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#include "Hover.h"

#include "Tests.h"

// The bar beside the bubble under the pointer.
class HoverTest : public QObject
{
    Q_OBJECT
    static constexpr int BAR = 66;
    static QRectF bar(const QRectF &bubble, bool ours) { return {Hover::spot(bubble, ours, BAR, 700), QSizeF(BAR, Hover::HEIGHT)}; }

private Q_SLOTS:
    void theBarIsWhereTheListGoesOn()
    {
        QCOMPARE(Hover::spot({40, 100, 200, 36}, false, BAR, 700), QPointF(246, 102));
        QCOMPARE(Hover::spot({400, 100, 280, 200}, true, BAR, 700), QPointF(400 - Hover::GAP - BAR, 104));
        // Without room it lies on the corner.
        QCOMPARE(Hover::spot({8, 100, 340, 60}, false, BAR, 360), QPointF(348 - Hover::GAP - BAR, 84));
        QCOMPARE(Hover::spot({8, 100, 340, 60}, true, BAR, 360), QPointF(14, 84));
    }

    void thePointerCanGoFromTheBubbleToTheBar()
    {
        const QRectF theirs(40, 100, 200, 36), besideTheirs = bar(theirs, false);
        QVERIFY(Hover::isAbout(theirs, besideTheirs, 100, 110));
        // On the way, and on the bar.
        QVERIFY(Hover::isAbout(theirs, besideTheirs, 243, 110) && Hover::isAbout(theirs, besideTheirs, 300, 110));
        QVERIFY(!Hover::isAbout(theirs, besideTheirs, 330, 110) && !Hover::isAbout(theirs, besideTheirs, 100, 150));
        // Without a bar only the bubble counts.
        QVERIFY(!Hover::isAbout(theirs, {}, 243, 110));
        const QRectF ours(400, 100, 280, 36), besideOurs = bar(ours, true);
        QVERIFY(Hover::isAbout(ours, besideOurs, 396, 110) && Hover::isAbout(ours, besideOurs, 340, 110));
        QVERIFY(!Hover::isAbout(ours, besideOurs, 300, 110));
    }
};

CONFLUENCE_TEST(HoverTest, "hover")
#include "hover.moc"
