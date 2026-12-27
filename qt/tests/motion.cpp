// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#include "Motion.h"

#include "Paths.h"
#include "Tests.h"
#include "Theme.h"

#include <QDBusVariant>
#include <QJsonDocument>
#include <QSaveFile>
#include <QSignalSpy>

// Whether things move and for how long, from the user's choice and what the
// system says.
class MotionTest : public QObject
{
    Q_OBJECT
    static QString config(const char *name) { return qEnvironmentVariable("XDG_CONFIG_HOME") + QLatin1Char('/') + QLatin1String(name); }
    static void write(const QString &path, const QByteArray &text)
    {
        QDir().mkpath(QFileInfo(path).path());
        QSaveFile file(path);
        QVERIFY(file.open(QIODevice::WriteOnly) && file.write(text) == text.size() && file.commit());
    }
    static void plasma(const char *factor)
    {
        write(config("kdeglobals"), factor ? QByteArray("[KDE]\nAnimationDurationFactor=") + factor + '\n' : QByteArray("[General]\nother=1\n"));
    }
    // As the settings portal reports a change.
    static void report(Motion &motion, const char *group, const char *key, const QVariant &value)
    {
        QVERIFY(QMetaObject::invokeMethod(&motion, "settingChanged", QString::fromLatin1(group), QString::fromLatin1(key), QDBusVariant(value)));
    }
    static QList<int> lengths(const Motion &motion) { return {motion.quick(), motion.normal(), motion.slow(), motion.press(), motion.flash()}; }
    const QList<int> usual{120, 180, 240, 90, 900}, none{0, 0, 0, 0, 0};

private Q_SLOTS:
    void init()
    {
        QDir(paths::configDir()).removeRecursively();
        QFile::remove(config("kdeglobals"));
        qunsetenv("XDG_CURRENT_DESKTOP");
    }

    void everySettingInEveryStateOfTheSystem_data()
    {
        QTest::addColumn<QString>("choice");
        QTest::addColumn<bool>("still");
        QTest::addColumn<qreal>("factor");
        QTest::addColumn<bool>("on");
        QTest::addColumn<qreal>("scale");
        const auto row = [](const char *choice, bool still, qreal factor, bool on, qreal scale) {
            QTest::addRow("%s, %s, Plasma %g", *choice ? choice : "nothing chosen", still ? "still" : "moving", factor) << QString::fromLatin1(choice) << still << factor << on << scale;
        };
        // A word from a later version is as none.
        for (const char *system : {"system", "", "sometimes"}) {
            row(system, false, 1, true, 1);
            row(system, true, 1, false, 1);
            row(system, false, 0, false, 1);
            row(system, false, 0.5, true, 0.5);
            row(system, false, 2, true, 1);
            row(system, true, 0.5, false, 0.5);
        }
        for (const qreal factor : {0.0, 0.5, 1.0, 2.0}) {
            for (const bool still : {false, true}) {
                row("on", still, factor, true, 1);
                row("off", still, factor, false, 1);
            }
        }
    }
    void everySettingInEveryStateOfTheSystem()
    {
        QFETCH(const QString, choice);
        QFETCH(const bool, still);
        QFETCH(const qreal, factor);
        const Motion::Way way = Motion::decide(choice, {}, still, factor);
        QTEST(way.on, "on");
        QTEST(way.scale, "scale");
        QCOMPARE(way.choice, choice == "on" || choice == "off" ? choice : "system");
        // While nothing is chosen, stickers play on their own only where the
        // rest moves too.
        QCOMPARE(way.media, way.on ? "always" : "tap");
        QCOMPARE(Motion::decide(choice, "at times", still, factor).media, way.media);
        // Chosen, it does not depend on it.
        for (const char *media : {"always", "tap", "never"})
            QCOMPARE(Motion::decide(choice, media, still, factor).media, media);
    }

    void theSwitchTakesEffectAtOnceAndIsKept()
    {
        Theme theme;
        Motion motion(&theme);
        QVERIFY(motion.on());
        QCOMPARE(lengths(motion), usual);
        QSignalSpy changed(&motion, &Motion::changed);
        theme.set("motion", "off");
        QCOMPARE(changed.size(), 1);
        QVERIFY(!motion.on());
        QCOMPARE(lengths(motion), none);
        QCOMPARE(motion.media(), "tap");
        theme.set("media_motion", "never");
        QCOMPARE(motion.media(), "never");
        // Another setting changes nothing here.
        changed.clear();
        theme.set("radius", 4);
        QCOMPARE(changed.size(), 0);
        theme.set("motion", "on");
        QCOMPARE(lengths(motion), usual);
        QCOMPARE(motion.media(), "never");

        const Theme again;
        QCOMPARE(again.look()["motion"], "on");
        QCOMPARE(again.look()["media_motion"], "never");
    }

    // What goes down under a finger does so only while things move. A movement
    // without an end is stopped by the switch, and keeps its length: with one of
    // zero it would run as fast as it can.
    void whatHasNoEndKeepsItsLength()
    {
        Theme theme;
        Motion motion(&theme);
        const auto endless = [&motion] { return QList<int>{motion.turn(), motion.beat(), motion.breath(), motion.breathLater(), motion.wave(), motion.waveLater(), motion.patience()}; };
        const QList<int> before = endless();
        QCOMPARE(motion.pressed(), 0.92);
        theme.set("motion", "off");
        QCOMPARE(motion.pressed(), 1.0);
        QCOMPARE(endless(), before);
        QVERIFY(!before.contains(0));
    }

    // Every field is written, as the other interface does; what is not chosen
    // says so.
    void bothKeysAreInTheFile()
    {
        Theme theme;
        theme.set("scheme", "dark");
        QFile file(paths::configDir() + QStringLiteral("/appearance.json"));
        QVERIFY(file.open(QIODevice::ReadOnly));
        const QJsonObject saved = QJsonDocument::fromJson(file.readAll()).object();
        QCOMPARE(saved["motion"], "system");
        QVERIFY(saved.contains("media_motion"));
        QVERIFY(saved["media_motion"].isNull());
        QVERIFY(!theme.look().contains("media_motion"));
    }

    void theFactorOfPlasmaCountsInPlasma()
    {
        plasma("0.5");
        Theme theme;
        QCOMPARE(lengths(Motion(&theme)), usual);
        qputenv("XDG_CURRENT_DESKTOP", "KDE");
        Motion motion(&theme);
        QCOMPARE(lengths(motion), (QList<int>{60, 90, 120, 45, 450}));
        // It is followed while the program runs.
        plasma("0");
        QTRY_VERIFY(!motion.on());
        QCOMPARE(motion.media(), "tap");
        QCOMPARE(motion.choice(), "system");
        theme.set("motion", "on");
        QCOMPARE(lengths(motion), usual);
        theme.set("motion", "system");
        QVERIFY(!motion.on());
        plasma("3.0");
        QTRY_COMPARE(lengths(motion), usual);
        plasma(nullptr);
        QTRY_COMPARE(lengths(motion), usual);
    }

    // As those who keep their settings in a folder of their own have it: what
    // is written goes to the other end of the link.
    void aFileThatIsALinkIsFollowedToo()
    {
        const QString kept = QDir::homePath() + QStringLiteral("/kept/kdeglobals");
        // Each text is of another length than the one before: of the same, and
        // in the same millisecond, QSettings takes it for the old one.
        write(kept, "[KDE]\nAnimationDurationFactor=1.000\n");
        QVERIFY(QFile::link(kept, config("kdeglobals")));
        qputenv("XDG_CURRENT_DESKTOP", "KDE");
        Theme theme;
        Motion motion(&theme);
        QCOMPARE(lengths(motion), usual);
        for (const char *factor : {"0", "0.5", "0"}) {
            QFile file(kept);
            QVERIFY(file.open(QIODevice::WriteOnly) && file.write(QByteArray("[KDE]\nAnimationDurationFactor=") + factor + '\n') > 0);
            file.close();
            QTRY_COMPARE(motion.normal(), int(180 * QByteArray(factor).toDouble()));
        }
        // Replaced there, and once more.
        for (const char *factor : {"0.5", "0"}) {
            write(kept, QByteArray("[KDE]\nAnimationDurationFactor=") + factor + '\n');
            QTRY_COMPARE(motion.normal(), int(180 * QByteArray(factor).toDouble()));
        }
    }

    void whatThePortalSaysIsFollowed()
    {
        Theme theme;
        Motion motion(&theme);
        constexpr auto gnome = "org.gnome.desktop.interface", any = "org.freedesktop.appearance";
        report(motion, gnome, "enable-animations", false);
        QVERIFY(!motion.on());
        report(motion, gnome, "cursor-size", 24);
        report(motion, any, "color-scheme", 1u);
        QVERIFY(!motion.on());
        // Wrapped again, as an answer is.
        report(motion, gnome, "enable-animations", QVariant::fromValue(QDBusVariant(true)));
        QVERIFY(motion.on());
        report(motion, any, "reduced-motion", 1u);
        QVERIFY(!motion.on());
        theme.set("motion", "on");
        QVERIFY(motion.on());
        theme.set("motion", "system");
        QVERIFY(!motion.on());
        report(motion, any, "reduced-motion", 0u);
        QVERIFY(motion.on());
    }
};

CONFLUENCE_TEST(MotionTest, "motion")
#include "motion.moc"
