// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#include "EnterKey.h"

#include "Link.h"
#include "Peer.h"
#include "Settings.h"
#include "Tests.h"

#include <QInputMethodEvent>
#include <QKeyEvent>
#include <QSignalSpy>

// What the Enter key does where a message is written.
class EnterKeyTest : public QObject
{
    Q_OBJECT
    // What gets as far as the field.
    struct Field : QObject {
        QStringList got;
        bool event(QEvent *event) override
        {
            if (event->type() == QEvent::KeyPress)
                got.append(QStringLiteral("key %1").arg(static_cast<QKeyEvent *>(event)->key() == Qt::Key_A ? QStringLiteral("A") : QStringLiteral("Enter")));
            else if (event->type() == QEvent::InputMethod)
                got.append(QStringLiteral("text ") + static_cast<QInputMethodEvent *>(event)->commitString());
            else
                return QObject::event(event);
            return true;
        }
    };
    Field field_;

    // Gives it the key, and says what became of that.
    QStringList key(int key, Qt::KeyboardModifiers held = Qt::NoModifier)
    {
        field_.got.clear();
        QKeyEvent event(QEvent::KeyPress, key, held);
        QCoreApplication::sendEvent(&field_, &event);
        return field_.got;
    }
    QStringList text(const QString &text)
    {
        field_.got.clear();
        QInputMethodEvent event;
        event.setCommitString(text);
        QCoreApplication::sendEvent(&field_, &event);
        return field_.got;
    }

private Q_SLOTS:
    void goingUpLeadsToTheLastMessageFromAnEmptyField()
    {
        QVERIFY(EnterKey::leavesUp(Qt::NoModifier, "") && EnterKey::leavesUp(Qt::KeypadModifier, ""));
        // In a text it goes a line up, and with another key it is a shortcut.
        QVERIFY(!EnterKey::leavesUp(Qt::NoModifier, "a") && !EnterKey::leavesUp(Qt::NoModifier, " ") && !EnterKey::leavesUp(Qt::NoModifier, "\n"));
        QVERIFY(!EnterKey::leavesUp(Qt::AltModifier, "") && !EnterKey::leavesUp(Qt::ShiftModifier, ""));
    }

    void enterDoesWhatWasChosen()
    {
        for (const bool wide : {true, false}) {
            QCOMPARE(EnterKey::sends("auto", wide, Qt::NoModifier), wide);
            QVERIFY(EnterKey::sends("on", wide, Qt::NoModifier));
            QVERIFY(!EnterKey::sends("off", wide, Qt::NoModifier));
            // What the version after this one may have is what it does by itself.
            QCOMPARE(EnterKey::sends("sometimes", wide, Qt::NoModifier), wide);
            for (const char *choice : {"auto", "on", "off"}) {
                QVERIFY(EnterKey::sends(choice, wide, Qt::ControlModifier));
                QVERIFY(EnterKey::sends(choice, wide, Qt::ControlModifier | Qt::ShiftModifier));
                QVERIFY(!EnterKey::sends(choice, wide, Qt::ShiftModifier));
                // The one of the numbers is one as any other.
                QCOMPARE(EnterKey::sends(choice, wide, Qt::KeypadModifier), EnterKey::sends(choice, wide, Qt::NoModifier));
            }
        }
    }

    void aKeyboardOnTheScreenMayGiveItAsText()
    {
        EnterKey enter;
        QSignalSpy sent(&enter, &EnterKey::sent);
        enter.setField(&field_);
        enter.setProperty("wide", true);
        QCOMPARE(key(Qt::Key_A), QStringList("key A"));
        QCOMPARE(sent.size(), 0);
        QCOMPARE(key(Qt::Key_Return), QStringList());
        QCOMPARE(key(Qt::Key_Enter, Qt::KeypadModifier), QStringList());
        QCOMPARE(sent.size(), 2);
        QCOMPARE(key(Qt::Key_Return, Qt::ShiftModifier), QStringList("key Enter"));
        QCOMPARE(sent.size(), 2);
        // The word that ends with it is written first.
        QCOMPARE(text("\n"), QStringList("text "));
        QCOMPARE(sent.size(), 3);
        QCOMPARE(text("hola\n"), QStringList("text hola"));
        QCOMPARE(sent.size(), 4);
        // A text with lines of its own is no key.
        QCOMPARE(text("one\ntwo\n"), QStringList("text one\ntwo\n"));
        QCOMPARE(text("one\ntwo"), QStringList("text one\ntwo"));
        QCOMPARE(text("hola"), QStringList("text hola"));
        QCOMPARE(sent.size(), 4);
        // On a narrow window it begins a line.
        enter.setProperty("wide", false);
        QCOMPARE(key(Qt::Key_Return), QStringList("key Enter"));
        QCOMPARE(text("hola\n"), QStringList("text hola\n"));
        QCOMPARE(sent.size(), 4);
        QCOMPARE(key(Qt::Key_Return, Qt::ControlModifier), QStringList());
        QCOMPARE(sent.size(), 5);
        // It is that of no other field any more.
        enter.setField(nullptr);
        QCOMPARE(key(Qt::Key_Return, Qt::ControlModifier), QStringList("key Enter"));
        QCOMPARE(sent.size(), 5);
    }

    void whatWasChosenHoldsWhileTheDaemonIsAway()
    {
        Peer peer;
        const auto told = [&peer](const char *kind, const char *choice) {
            return QJsonObject{{kind, "settings"}, {"settings", QJsonObject{{"composer", QJsonObject{{"enter_sends", choice}}}}}, {"status", QJsonObject()}};
        };
        peer.settings = told("reply", "on");
        Link link;
        Settings settings(&link);
        EnterKey::setSettings(&settings);
        EnterKey enter;
        QSignalSpy sent(&enter, &EnterKey::sent);
        enter.setField(&field_);
        QCOMPARE(key(Qt::Key_Return), QStringList("key Enter"));
        link.start();
        QTRY_VERIFY(settings.known());
        QCOMPARE(key(Qt::Key_Return), QStringList());
        peer.leave();
        QTRY_VERIFY(!settings.known());
        QCOMPARE(key(Qt::Key_Return), QStringList());
        QCOMPARE(sent.size(), 2);
        // One that is made later knows it at once.
        peer.settings = told("reply", "off");
        peer.listen();
        QTRY_VERIFY(settings.known());
        enter.setField(nullptr);
        EnterKey other;
        other.setProperty("wide", true);
        other.setField(&field_);
        QCOMPARE(key(Qt::Key_Return), QStringList("key Enter"));
        EnterKey::setSettings(nullptr);
    }
};

CONFLUENCE_TEST(EnterKeyTest, "enterkey")
#include "enterkey.moc"
