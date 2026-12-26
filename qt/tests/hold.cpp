// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#include "Hold.h"

#include "Tests.h"

// The finger on the microphone, without one.
class HoldTest : public QObject
{
    Q_OBJECT
    struct Told : hold::Records {
        QStringList told;
        bool starts = true;
        bool start() override
        {
            told.append(QStringLiteral("start"));
            return starts;
        }
        void send() override { told.append(QStringLiteral("send")); }
        void cancel() override { told.append(QStringLiteral("cancel")); }
        void lock() override { told.append(QStringLiteral("lock")); }
    };

private Q_SLOTS:
    void itRecordsWhileItIsHeldAndSendsWhenItIsLetGo()
    {
        Told recorder;
        Hold hold;
        hold.press(1000, recorder);
        QVERIFY(hold.isHeld() && !hold.lasts(1299) && hold.lasts(1300));
        // Not as far as it takes, in any direction.
        hold.moves(-99, -63, recorder);
        hold.moves(300, 300, recorder);
        QVERIFY(hold.isHeld());
        hold.release(1300, recorder);
        QCOMPARE(recorder.told, QStringList({"start", "send"}));
        QVERIFY(!hold.isHeld() && !hold.lasts(9999));
    }

    void toTheLeftThrowsItAway()
    {
        Told recorder;
        Hold hold;
        hold.press(0, recorder);
        hold.moves(-100, 0, recorder);
        QVERIFY(!hold.isHeld());
        // What comes after that is no matter of it.
        hold.moves(0, -200, recorder);
        hold.release(5000, recorder);
        QCOMPARE(recorder.told, QStringList({"start", "cancel"}));
    }

    void upHasItGoOnWithoutTheFinger()
    {
        Told recorder;
        Hold hold;
        hold.press(0, recorder);
        hold.moves(-20, -64, recorder);
        QVERIFY(!hold.isHeld());
        hold.moves(-300, -64, recorder);
        hold.release(5000, recorder);
        QCOMPARE(recorder.told, QStringList({"start", "lock"}));
    }

    void aTapLocksIt()
    {
        Told recorder;
        Hold hold;
        hold.press(0, recorder);
        hold.release(299, recorder);
        QCOMPARE(recorder.told, QStringList({"start", "lock"}));
        QVERIFY(!hold.isHeld());
    }

    // The system takes it for a gesture of its own, or another window comes.
    void aFingerThatIsTakenAwayLosesNothing()
    {
        Told recorder;
        Hold hold;
        hold.press(0, recorder);
        hold.lose(recorder);
        hold.lose(recorder);
        hold.release(5000, recorder);
        QCOMPARE(recorder.told, QStringList({"start", "lock"}));
        // The recorder ended by itself.
        hold.press(6000, recorder);
        hold.forget();
        hold.release(9000, recorder);
        QCOMPARE(recorder.told, QStringList({"start", "lock", "start"}));
    }

    void whatDoesNotStartIsNotHeld()
    {
        Told recorder;
        recorder.starts = false;
        Hold hold;
        hold.press(0, recorder);
        QVERIFY(!hold.isHeld());
        hold.moves(-300, 0, recorder);
        hold.release(5000, recorder);
        QCOMPARE(recorder.told, QStringList("start"));
    }

    void theHintGoesWithTheFinger()
    {
        QCOMPARE(hold::hint(0), 1.0);
        QCOMPARE(hold::hint(40), 1.0);
        QCOMPARE(hold::hint(-25), 0.75);
        QCOMPARE(hold::hint(-100), 0.0);
        QCOMPARE(hold::hint(-400), 0.0);
    }
};

CONFLUENCE_TEST(HoldTest, "hold")
#include "hold.moc"
