// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#include "WindowFile.h"

#include "Tests.h"

#include <QFile>
#include <QTemporaryDir>

// The size that the window was left with.
class WindowFileTest : public QObject
{
    Q_OBJECT

private Q_SLOTS:
    void aWindowComesBackAsItWasLeft()
    {
        const QTemporaryDir folder;
        // The folder is made when there is something to keep.
        const QString file = folder.filePath("confluence/window-qt.json");
        QCOMPARE(WindowSize::read(file), WindowSize());
        const WindowSize left{1234, 777, true};
        left.write(file);
        QCOMPARE(WindowSize::read(file), left);
        // The other interface has a window of its own.
        QVERIFY(WindowSize::file().endsWith("/confluence/window-qt.json"));
    }

    void aFileThatMakesNoSenseIsAsNone()
    {
        const QTemporaryDir folder;
        const QString file = folder.filePath("window-qt.json");
        const auto put = [&file](const char *text) {
            QFile out(file);
            QVERIFY(out.open(QIODevice::WriteOnly | QIODevice::Truncate));
            out.write(text);
        };
        for (const char *broken : {"", "{", "7", R"({"width": "wide"})"}) {
            put(broken);
            QVERIFY2(WindowSize::read(file) == WindowSize(), broken);
        }
        // What is there counts, and what else there is does not matter.
        put(R"({"width": 900, "place": "left"})");
        QCOMPARE(WindowSize::read(file), (WindowSize{900, WindowSize().height}));
    }

    void aWindowIsNotLargerThanTheScreen()
    {
        const WindowSize large{3000, 1900}, usual, none{0, -5, true};
        QCOMPARE(large.within({1920, 1080}), (WindowSize{1920, 1080}));
        QCOMPARE(large.within({}), large);
        QCOMPARE(usual.within({1920, 1080}), usual);
        QCOMPARE(usual.within({360, 720}), (WindowSize{360, 700}));
        // Nor smaller than it can be made.
        QCOMPARE(none.within({1920, 1080}), (WindowSize{300, 360, true}));
    }
};

CONFLUENCE_TEST(WindowFileTest, "windowfile")
#include "windowfile.moc"
