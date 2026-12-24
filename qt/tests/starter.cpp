// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#include "Starter.h"

#include "Tests.h"

// How the daemon is started. Nothing is: what systemd says comes from here.
class StarterTest : public QObject
{
    Q_OBJECT
    QStringList asked_;
    int runs_ = 0;
    // What systemd says next; the last one stays.
    QList<std::optional<QString>> says_;

    Starter::Systemd systemd()
    {
        return [this](const QStringList &arguments, const Starter::Answer &answer) {
            asked_.append(arguments.join(' '));
            answer(says_.size() > 1 ? says_.takeFirst() : says_.value(0));
        };
    }
    std::function<void()> run()
    {
        return [this] { ++runs_; };
    }

private Q_SLOTS:
    void init()
    {
        asked_.clear();
        says_.clear();
        runs_ = 0;
    }

    void theUnitIsWaitedForOnlyWhileItRuns()
    {
        for (const char *state : {"active", "activating", "reloading"}) {
            QVERIFY(Starter::stillStarting(state, 300));
            QVERIFY(!Starter::stillStarting(state, 2000));
        }
        // It ended, well or not, or there is no systemd.
        QVERIFY(!Starter::stillStarting("inactive", 300));
        QVERIFY(!Starter::stillStarting("failed", 300));
        QVERIFY(!Starter::stillStarting(std::nullopt, 300));
    }

    void aProgramThatIsNotInstalledStartsTheOneBesideIt()
    {
        Starter starter(false, systemd(), run());
        starter.begin();
        QCOMPARE(runs_, 1);
        QCOMPARE(asked_, QStringList());
    }

    void anInstalledOneAsksSystemdFirst()
    {
        says_ = {"", "activating", "active"};
        Starter starter(true, systemd(), run());
        starter.begin();
        QCOMPARE(asked_, QStringList({"start confluenced.service", "show --property=ActiveState --value confluenced.service"}));
        QTRY_VERIFY(asked_.size() > 3);
        // The daemon is up.
        starter.end();
        const qsizetype asked = asked_.size();
        QTest::qWait(250);
        QCOMPARE(asked_.size(), asked);
        QCOMPARE(runs_, 0);
    }

    void aUnitThatDoesNotBringItUpIsNotTheEnd()
    {
        // The user may not want the service to start with the session.
        says_ = {"", "active", "inactive"};
        Starter starter(true, systemd(), run());
        starter.begin();
        QCOMPARE(runs_, 0);
        QTRY_COMPARE(runs_, 1);
        // Without systemd, at once.
        says_ = {std::nullopt};
        starter.begin();
        QCOMPARE(runs_, 2);
        QTest::qWait(150);
        QCOMPARE(runs_, 2);
    }
};

CONFLUENCE_TEST(StarterTest, "starter")
#include "starter.moc"
