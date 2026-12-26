// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#include "QrCode.h"

#include "Tests.h"

// The codes that a phone is pointed at.
class QrCodeTest : public QObject
{
    Q_OBJECT

private Q_SLOTS:
    // How much fits is what tells the correction apart: these are the limits of
    // the strongest one.
    void aCodeIsAsLargeAsItsTextNeeds()
    {
        const QList<std::pair<int, int>> cases{{1, 21}, {7, 21}, {8, 25}, {14, 25}, {15, 29}, {44, 37}, {45, 41}, {119, 57}, {120, 61}, {155, 65}, {1273, 177}};
        for (const auto &[length, side] : cases) {
            const QrCode code = QrCode::of(QByteArray(length, 'a'));
            QVERIFY2(code.side == side, qPrintable(QStringLiteral("%1 bytes: %2").arg(length).arg(code.side)));
            QCOMPARE(code.dark.size(), side * side);
        }
        QCOMPARE(QrCode::of(QByteArray(1274, 'a')).side, 0);
    }

    // Something lies in the middle of it: as much as can be is there twice.
    void itSaysThatItsCorrectionIsTheStrongest()
    {
        const QrCode code = QrCode::of("https://example.org/linking");
        // The first two bits of the format are the level, along the finder in
        // the top left corner; all of them are turned over by a fixed mask.
        const auto at = [&code](int x, int y) { return code.dark[y * code.side + x] ? 1 : 0; };
        const int level = (at(0, 8) << 1 | at(1, 8)) ^ (0x5412 >> 13);
        QCOMPARE(level, 2);
        // The same once more, under the finder in the bottom left corner.
        QCOMPARE((at(8, code.side - 1) << 1 | at(8, code.side - 2)) ^ (0x5412 >> 13), 2);
    }
};

CONFLUENCE_TEST(QrCodeTest, "qrcode")
#include "qrcode.moc"
