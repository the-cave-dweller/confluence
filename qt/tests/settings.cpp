// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#include "Settings.h"

#include "Link.h"
#include "Peer.h"
#include "Tests.h"
#include "Texts.h"

#include <QQmlComponent>
#include <QQmlContext>
#include <QQmlEngine>
#include <QSignalSpy>

// The settings the daemon keeps, and a control that shows one of them.
class SettingsTest : public QObject
{
    Q_OBJECT
    std::unique_ptr<Peer> peer_;
    std::unique_ptr<Link> link_;
    std::unique_ptr<Settings> settings_;
    std::unique_ptr<QQmlEngine> engine_;
    std::unique_ptr<QObject> control_;
    // The reply to `set_settings`.
    QJsonObject answer_;

    static QJsonObject told(const char *kind, bool keepsSent, int days, bool metered = false)
    {
        return {{kind, "settings"}, {"settings", QJsonObject{{"storage", QJsonObject{{"images_days", days}, {"sent_too", keepsSent}}}, {"playback", QJsonObject{{"speed", 100}}}}},
            {"status", QJsonObject{{"metered", metered}}}};
    }
    bool shown() const { return control_->property("checked").toBool(); }
    void greet()
    {
        QSignalSpy greeted(link_.get(), &Link::greeted);
        if (link_->up()) {
            peer_->leave();
            QTRY_VERIFY(!link_->up());
            peer_->listen();
        } else {
            link_->start();
        }
        QVERIFY(greeted.wait());
    }

private Q_SLOTS:
    void init()
    {
        peer_ = std::make_unique<Peer>();
        peer_->settings = told("reply", false, 30);
        answer_ = {{"reply", "ok"}};
        peer_->answer = [this](const QString &method, const QJsonObject &) { return method == "set_settings" ? answer_ : QJsonObject{{"reply", "ok"}}; };
        link_ = std::make_unique<Link>();
        settings_ = std::make_unique<Settings>(link_.get());
        engine_ = std::make_unique<QQmlEngine>();
        engine_->rootContext()->setContextProperty("Settings", settings_.get());
        QQmlComponent component(engine_.get());
        component.setData(R"(
            import QtQuick
            import QtQuick.Templates
            Switch {
                checked: Settings.values.storage?.sent_too ?? false
                onToggled: Settings.set("storage.sent_too", checked)
                function move() { toggle(); toggled(); }
            }
        )", {});
        control_.reset(component.create());
        QVERIFY2(control_, qPrintable(component.errorString()));
    }

    void cleanup()
    {
        control_.reset();
        engine_.reset();
        settings_.reset();
        link_.reset();
        peer_.reset();
    }

    void theyAreAskedForOnEveryConnection()
    {
        QVERIFY(!settings_->known());
        greet();
        QTRY_VERIFY(settings_->known());
        QCOMPARE(settings_->value("storage.images_days").toInt(), 30);
        QVERIFY(!settings_->value("storage.nothing").isValid());
        peer_->settings = told("reply", true, 7, true);
        greet();
        QTRY_COMPARE(settings_->value("storage.images_days").toInt(), 7);
        QVERIFY(shown());
        QCOMPARE(settings_->status()["metered"].toBool(), true);
        QCOMPARE(peer_->asked("get_settings").size(), 2);
        // Out of reach there are none.
        peer_->leave();
        QTRY_VERIFY(!settings_->known());
    }

    // As when the screen opens: a converter was installed since.
    void askingAgainShowsWhatIsNew()
    {
        settings_->ask();
        greet();
        QTRY_VERIFY(settings_->known());
        QCOMPARE(peer_->asked("get_settings").size(), 1);
        QVERIFY(!settings_->status()["metered"].toBool());
        answer_ = {};
        settings_->set("storage.images_days", 7);
        peer_->settings = told("reply", true, 30, true);
        settings_->ask();
        QTRY_VERIFY(settings_->status()["metered"].toBool());
        QCOMPARE(peer_->asked("get_settings").size(), 2);
        QVERIFY(shown());
        // What was changed and waits is not taken back by that.
        QCOMPARE(settings_->value("storage.images_days").toInt(), 7);

        // One that has none is not asked.
        peer_->hello["features"] = QJsonArray{"transfers"};
        greet();
        settings_->ask();
        QTest::qWait(30);
        QCOMPARE(peer_->asked("get_settings").size(), 2);
    }

    void anEventSendsNothing()
    {
        greet();
        QTRY_VERIFY(settings_->known());
        peer_->say(told("event", true, 7));
        QTRY_VERIFY(shown());
        QCOMPARE(settings_->value("storage.images_days").toInt(), 7);
        peer_->say(told("event", false, 7, true));
        QTRY_VERIFY(!shown());
        QTest::qWait(30);
        QCOMPARE(peer_->asked("set_settings").size(), 0);
    }

    void aChangeSendsOneKey()
    {
        greet();
        QTRY_VERIFY(settings_->known());
        answer_ = told("reply", true, 30);
        QVERIFY(QMetaObject::invokeMethod(control_.get(), "move"));
        QTRY_COMPARE(peer_->asked("set_settings").size(), 1);
        QCOMPARE(peer_->asked("set_settings").first(), (QJsonObject{{"method", "set_settings"}, {"changes", QJsonObject{{"storage", QJsonObject{{"sent_too", true}}}}}}));
        QTRY_VERIFY(settings_->value("storage.sent_too").toBool());
        QVERIFY(shown());
        QTest::qWait(30);
        QCOMPARE(peer_->asked("set_settings").size(), 1);
        // One that is deeper, and one that is taken away.
        settings_->set("notifications.accounts.whatsapp-1", QJsonValue::Null);
        QTRY_COMPARE(peer_->asked("set_settings").size(), 2);
        QCOMPARE(peer_->asked("set_settings").last()["changes"].toObject(),
            (QJsonObject{{"notifications", QJsonObject{{"accounts", QJsonObject{{"whatsapp-1", QJsonValue::Null}}}}}}));
    }

    void anErrorRestoresTheValue()
    {
        greet();
        QTRY_VERIFY(settings_->known());
        answer_ = {{"reply", "error"}, {"message", "Could not save the settings"}};
        QSignalSpy toasts(settings_.get(), &Settings::toast);
        QVERIFY(QMetaObject::invokeMethod(control_.get(), "move"));
        QVERIFY(shown());
        QTRY_COMPARE(toasts.size(), 1);
        QCOMPARE(toasts.first().first().toString(), text("Could not save the settings"));
        QVERIFY(!shown());
        QCOMPARE(settings_->value("storage.sent_too").toBool(), false);
        QTest::qWait(30);
        QCOMPARE(peer_->asked("set_settings").size(), 1);
    }

    // Each answer holds all the settings: that of the first change must not
    // take the second one back while it waits.
    void changesGoOneAfterTheOther()
    {
        greet();
        QTRY_VERIFY(settings_->known());
        answer_ = {};
        settings_->set("storage.images_days", 7);
        settings_->set("storage.sent_too", true);
        QCOMPARE(settings_->value("storage.images_days").toInt(), 7);
        QVERIFY(shown());
        QTRY_COMPARE(peer_->asked("set_settings").size(), 1);
        QTest::qWait(30);
        QCOMPARE(peer_->asked("set_settings").size(), 1);
        peer_->reply(peer_->idOf("set_settings"), told("reply", false, 7));
        QTRY_COMPARE(peer_->asked("set_settings").size(), 2);
        QCOMPARE(peer_->asked("set_settings").last()["changes"].toObject(), (QJsonObject{{"storage", QJsonObject{{"sent_too", true}}}}));
        QVERIFY(shown());
        // What is reported meanwhile does not, either.
        peer_->say(told("event", false, 7, true));
        QTRY_VERIFY(settings_->status()["metered"].toBool());
        QVERIFY(shown());
        // One that is refused goes back by itself; the other one stays.
        peer_->reply(peer_->idOf("set_settings"), {{"reply", "error"}, {"message", "Could not save the settings"}});
        QTRY_VERIFY(!shown());
        QCOMPARE(settings_->value("storage.images_days").toInt(), 7);
    }

    void aControlThatGoesBackAndForthEndsWhereItWasLeft()
    {
        greet();
        QTRY_VERIFY(settings_->known());
        answer_ = {};
        for (int i = 0; i < 3; ++i)
            QVERIFY(QMetaObject::invokeMethod(control_.get(), "move"));
        for (int i = 1; i <= 3; ++i) {
            QTRY_COMPARE(peer_->asked("set_settings").size(), i);
            const bool on = i % 2 == 1;
            QCOMPARE(peer_->asked("set_settings").last()["changes"].toObject()["storage"].toObject()["sent_too"].toBool(), on);
            peer_->reply(peer_->idOf("set_settings"), told("reply", on, 30));
            QTest::qWait(20);
            QVERIFY(shown());
        }
        // The value there is already is no change.
        settings_->set("storage.sent_too", true);
        QTest::qWait(30);
        QCOMPARE(peer_->asked("set_settings").size(), 3);
    }

    void whatWaitsIsForgottenWithTheDaemon()
    {
        greet();
        QTRY_VERIFY(settings_->known());
        answer_ = {};
        QSignalSpy toasts(settings_.get(), &Settings::toast);
        settings_->set("storage.images_days", 7);
        settings_->set("storage.sent_too", true);
        QTRY_COMPARE(peer_->asked("set_settings").size(), 1);
        answer_ = {{"reply", "ok"}};
        greet();
        QTRY_VERIFY(settings_->known());
        QTest::qWait(30);
        QCOMPARE(toasts.size(), 1);
        QVERIFY(!shown());
        QCOMPARE(peer_->asked("set_settings").size(), 1);
    }

    void anAccountIsOnePartHoweverItIsCalled()
    {
        QCOMPARE(Settings::parts("storage.images_days"), QStringList({"storage", "images_days"}));
        QCOMPARE(Settings::parts("auto_download.metered.max_mb"), QStringList({"auto_download", "metered", "max_mb"}));
        QCOMPARE(Settings::parts("notifications.accounts.matrix-@a:b.org"), QStringList({"notifications", "accounts", "matrix-@a:b.org"}));
        QCOMPARE(Settings::parts("accounts.connect.a.b"), QStringList({"accounts", "connect", "a.b"}));
        QCOMPARE(Settings::parts("calls.rotation.libcamera_input.camera1"), QStringList({"calls", "rotation", "libcamera_input.camera1"}));
    }

    void theDaemonHearsOfAMeteredConnection()
    {
        settings_->setMetered(true);
        greet();
        QTRY_COMPARE(peer_->asked("network_hint").size(), 1);
        QCOMPARE(peer_->asked("network_hint").first()["metered"], true);
        settings_->setMetered(true);
        settings_->setMetered(false);
        QTRY_COMPARE(peer_->asked("network_hint").size(), 2);
        QCOMPARE(peer_->asked("network_hint").last()["metered"], false);
        // And again whenever it starts anew.
        greet();
        QTRY_COMPARE(peer_->asked("network_hint").size(), 3);
    }

    void aDaemonWithoutThemIsNotAsked()
    {
        peer_->hello["features"] = QJsonArray{"transfers"};
        settings_->setMetered(true);
        greet();
        settings_->set("storage.sent_too", true);
        settings_->setMetered(false);
        QTest::qWait(30);
        QVERIFY(!settings_->known());
        QCOMPARE(peer_->asked("get_settings").size() + peer_->asked("set_settings").size() + peer_->asked("network_hint").size(), 0);
    }
};

CONFLUENCE_TEST(SettingsTest, "settings")
#include "settings.moc"
