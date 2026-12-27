// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#include "Accounts.h"

#include "Link.h"
#include "Peer.h"
#include "Preferences.h"
#include "Settings.h"
#include "Storage.h"
#include "Tests.h"
#include "Texts.h"

#include <QSignalSpy>

// The accounts in the settings: how each is doing, and what is done with it.
class AccountsTest : public QObject
{
    Q_OBJECT
    struct Program {
        Link link;
        Accounts accounts{&link};
        ChatList chats{&link, &accounts};
        Settings settings{&link};
        Storage storage{&link, &accounts, &chats};
        Preferences preferences{&link, &accounts, &settings, &storage};
    };
    std::unique_ptr<Peer> peer_;
    std::unique_ptr<Program> p_;

    static QJsonObject account(const char *state, const char *protocol = "telegram") { return {{"id", "a"}, {"protocol", protocol}, {"label", "+34 600"}, {"state", QJsonObject{{"state", state}, {"message", "Connection lost"}}}}; }
    static QJsonObject beeper(const char *state)
    {
        QJsonObject out = account(state, "matrix");
        out["label"] = "@me:beeper.com";
        out["bridges"] = QJsonArray{QJsonObject{{"network", "whatsapp"}, {"connected", true}, {"detail", "fine"}}, QJsonObject{{"network", "discordgo"}, {"connected", false}, {"detail", "Logged out"}}};
        return out;
    }
    QVariantMap shown() const { return p_->preferences.accounts()["a"].toMap(); }
    QVariantMap itsRow(const char *name) const { return shown()["rows"].toMap()[QLatin1String(name)].toMap(); }
    void start()
    {
        peer_->hello["features"] = QJsonArray{"settings", "switches", "storage"};
        p_->link.start();
        QTRY_VERIFY(p_->settings.known());
    }

private Q_SLOTS:
    void init()
    {
        peer_ = std::make_unique<Peer>();
        peer_->settings = {{"reply", "settings"}, {"settings", QJsonObject{{"notifications", QJsonObject{{"enabled", true}}}}}, {"status", QJsonObject{}}};
        p_ = std::make_unique<Program>();
    }

    void cleanup()
    {
        p_.reset();
        peer_.reset();
    }

    void aStateHasAColourAndFewWords()
    {
        QCOMPARE(Lamp::of(account("online"), false), (Lamp{"well", text("Online")}));
        QCOMPARE(Lamp::of(account("connecting"), false), (Lamp{"trying", text("Connecting…")}));
        QCOMPARE(Lamp::of(account("needs_login"), false), (Lamp{"failed", text("Needs to be linked again")}));
        QCOMPARE(Lamp::of(account("error"), false), (Lamp{"failed", text("Error")}));
        QCOMPARE(Lamp::of(account("offline"), false), (Lamp{"off", text("Offline")}));
        QCOMPARE(Lamp::of(account("something new"), false), (Lamp{"off", text("Offline")}));
        // What the user chose, whatever it said last.
        QCOMPARE(Lamp::of(account("error"), true), (Lamp{"off", text("Paused")}));
    }

    void theNoticeOfAnAccountToLinkAgainGoesOnceItWasSeen()
    {
        // A service of this version: the notice is of the accounts.
        p_->link.start();
        QTRY_VERIFY(p_->settings.known());
        p_->accounts.replace({account("needs_login")});
        QVERIFY(p_->accounts.notice().endsWith(text("Needs to be linked again")));
        p_->accounts.relinkSeen();
        QCOMPARE(p_->accounts.notice(), QString());
        // It is linked, and then that happens again.
        p_->accounts.replace({account("online")});
        p_->accounts.replace({account("needs_login")});
        QVERIFY(p_->accounts.notice().endsWith(text("Needs to be linked again")));
    }

    void noNetworkIsConnectedThroughAnAccountThatIsNot()
    {
        const QJsonObject on{{"connected", true}}, off{{"connected", false}};
        QCOMPARE(Lamp::ofBridge(on, account("online"), false), (Lamp{"well", text("Online")}));
        QCOMPARE(Lamp::ofBridge(off, account("online"), false), (Lamp{"failed", text("Offline")}));
        QCOMPARE(Lamp::ofBridge(on, account("needs_login"), false), (Lamp{"off", text("Offline")}));
        QCOMPARE(Lamp::ofBridge(on, account("online"), true), (Lamp{"off", text("Offline")}));
    }

    void anAccountGoesByItsNameOrItsNetwork()
    {
        p_->accounts.replace({account("online")});
        QCOMPARE(shown()["name"].toString(), "Telegram");
        QJsonObject named = account("online");
        named["display_name"] = "Ana";
        p_->accounts.replace({named});
        QCOMPARE(shown()["name"].toString(), "Ana");
        QCOMPARE(shown()["network"].toString(), "Telegram");
        QCOMPARE(shown()["address"].toString(), "+34 600");
        QCOMPARE(shown()["signIn"].toString(), "telegram");
        p_->accounts.replace({beeper("online")});
        QCOMPARE(shown()["signIn"].toString(), "beeper");
    }

    void whatIsBehindItAndWhatIsWrong()
    {
        p_->accounts.replace({beeper("online")});
        QVariantList behind = shown()["networks"].toList();
        QCOMPARE(behind.size(), 2);
        QCOMPARE(behind[0].toMap()["name"].toString(), "WhatsApp");
        QCOMPARE(behind[0].toMap()["detail"].toString(), "");
        QCOMPARE(behind[1].toMap()["name"].toString(), "Discord");
        QCOMPARE(behind[1].toMap()["light"].toString(), "failed");
        QCOMPARE(behind[1].toMap()["detail"].toString(), "Logged out");
        QVERIFY(!shown().contains("problem"));
        p_->accounts.replace({account("error")});
        QCOMPARE(shown()["problem"].toString(), text("Connection lost"));
    }

    void itIsPausedAndConnectedAgain()
    {
        p_->accounts.replace({account("online")});
        start();
        QCOMPARE(p_->preferences.rows()["accounts.connect.a"].toMap()["on"], QVariant(true));
        QVERIFY(!itsRow("reconnect")["greyed"].toBool());
        const QJsonObject changes{{"accounts", QJsonObject{{"connect", QJsonObject{{"a", false}}}}}};
        peer_->answer = [changes](const QString &method, const QJsonObject &) { return method == "set_settings" ? QJsonObject{{"reply", "settings"}, {"settings", changes}, {"status", QJsonObject()}} : QJsonObject{{"reply", "ok"}}; };
        p_->settings.set("accounts.connect.a", false);
        QTRY_COMPARE(peer_->asked("set_settings").size(), 1);
        QCOMPARE(peer_->asked("set_settings").first()["changes"].toObject(), changes);
        QTest::qWait(30);
        QCOMPARE(p_->preferences.rows()["accounts.connect.a"].toMap()["on"], QVariant(false));
        QCOMPARE(shown()["word"].toString(), text("Paused"));
        QVERIFY(itsRow("reconnect")["greyed"].toBool());
        p_->accounts.reconnect("a");
        QTRY_COMPARE(peer_->asked("reconnect_account").size(), 1);
        QCOMPARE(peer_->asked("reconnect_account").first()["account"].toString(), "a");
    }

    void oneThatIsRemovedIsAskedForOnce()
    {
        p_->accounts.replace({account("online")});
        start();
        peer_->answer = [](const QString &method, const QJsonObject &) { return method == "remove_account" ? QJsonObject() : QJsonObject{{"reply", "ok"}}; };
        p_->accounts.remove("a");
        p_->accounts.remove("a");
        QTRY_COMPARE(peer_->asked("remove_account").size(), 1);
        QCOMPARE(p_->accounts.property("leaving").toStringList(), QStringList("a"));
        QSignalSpy complaints(&p_->accounts, &Accounts::complaint);
        peer_->reply(peer_->idOf("remove_account"), {{"reply", "error"}, {"message", "not now"}});
        QTRY_COMPARE(complaints.size(), 1);
        QVERIFY(p_->accounts.property("leaving").toStringList().isEmpty());
        QCOMPARE(peer_->asked("remove_account").size(), 1);
    }

    // A row has its value, and its words when there are several.
    void theRowsHaveTheirValues()
    {
        p_->accounts.replace({account("online")});
        QCOMPARE(p_->preferences.about()["media"].toMap()["standing"].toString(), "away");
        peer_->settings["settings"] = QJsonObject{{"notifications", QJsonObject{{"enabled", false}, {"groups", "none"}}},
            {"auto_download", QJsonObject{{"metered", QJsonObject{{"images", true}, {"max_mb", 2}}}}}, {"storage", QJsonObject{{"images_days", 7}}}};
        QSignalSpy changes(&p_->preferences, &Preferences::changed);
        start();
        QVERIFY(changes.size() > 0);
        const QVariantMap rows = p_->preferences.rows();
        QCOMPARE(rows["notifications.enabled"].toMap()["on"], QVariant(false));
        const QVariantMap groups = rows["notifications.groups"].toMap();
        QCOMPARE(groups["value"].toString(), "none");
        QCOMPARE(groups["ways"].toList().size(), 3);
        QVERIFY(groups["greyed"].toBool());
        QCOMPARE(rows["auto_download.metered"].toMap()["summary"].toString(), pages::ruleSummary(QJsonObject{{"images", true}, {"max_mb", 2}}));
        QCOMPARE(p_->preferences.about()["media"].toMap()["standing"].toString(), "rows");
        QVERIFY(!p_->preferences.question("storage.images_days", 1)["title"].toString().isEmpty());
        QVERIFY(p_->preferences.question("storage.images_days", 30)["title"].toString().isEmpty());
        QCOMPARE(peer_->asked("set_settings").size(), 0);
    }

    // An older one is ended only when no call would be cut.
    void itIsReplacedOnlyWithoutACall()
    {
        const QJsonObject call{{"id", "c"}, {"account", "a"}, {"chat", "ana"}, {"state", QJsonObject{{"state", "active"}}}};
        QJsonArray calls{call};
        peer_->answer = [&](const QString &method, const QJsonObject &) { return method == "list_calls" ? QJsonObject{{"reply", "calls"}, {"calls", calls}} : QJsonObject{{"reply", "ok"}}; };
        start();
        const auto replaceable = [this] { return p_->preferences.property("replaceable").toBool(); };
        p_->preferences.lookForCalls();
        QTRY_COMPARE(peer_->asked("list_calls").size(), 1);
        QTest::qWait(30);
        QVERIFY(!replaceable());
        // The call ends, and another one begins.
        calls = {};
        peer_->say({{"event", "call"}, {"call", call}});
        QTRY_VERIFY(replaceable());
        calls = {call};
        peer_->say({{"event", "call"}, {"call", call}});
        QTRY_COMPARE(peer_->asked("list_calls").size(), 3);
        QTest::qWait(30);
        QVERIFY(!replaceable());
        calls = {};
        peer_->say({{"event", "call"}, {"call", call}});
        QTRY_VERIFY(replaceable());

        // One that nobody was told of yet when the button was pressed.
        calls = {call};
        p_->preferences.replaceDaemon();
        QVERIFY(!replaceable());
        QTRY_COMPARE(peer_->asked("list_calls").size(), 5);
        QTest::qWait(30);
        QCOMPARE(peer_->asked("quit").size(), 0);
        calls = {};
        p_->preferences.lookForCalls();
        QTRY_VERIFY(replaceable());
        p_->preferences.replaceDaemon();
        QVERIFY(!replaceable());
        QTRY_COMPARE(peer_->asked("quit").size(), 1);
    }

    // Two questions are on their way: the later answer to the earlier one
    // says nothing.
    void anAnswerFromBeforeTheCallDoesNotCount()
    {
        peer_->answer = [](const QString &method, const QJsonObject &) { return method == "list_calls" ? QJsonObject() : QJsonObject{{"reply", "ok"}}; };
        start();
        p_->preferences.lookForCalls();
        QTRY_COMPARE(peer_->asked("list_calls").size(), 1);
        const qint64 before = peer_->idOf("list_calls");
        peer_->say({{"event", "call"}, {"call", QJsonObject{{"id", "c"}}}});
        QTRY_COMPARE(peer_->asked("list_calls").size(), 2);
        peer_->reply(peer_->idOf("list_calls"), {{"reply", "calls"}, {"calls", QJsonArray{QJsonObject{{"id", "c"}}}}});
        peer_->reply(before, {{"reply", "calls"}, {"calls", QJsonArray{}}});
        QTest::qWait(50);
        QVERIFY(!p_->preferences.property("replaceable").toBool());
        // The next connection is another matter: nobody looks at that page.
        peer_->leave();
        QTRY_VERIFY(!p_->link.up());
        peer_->listen();
        QTRY_VERIFY_WITH_TIMEOUT(p_->settings.known(), 10'000);
        peer_->say({{"event", "call"}, {"call", QJsonObject{{"id", "c"}}}});
        QTest::qWait(50);
        QCOMPARE(peer_->asked("list_calls").size(), 2);
    }
};

CONFLUENCE_TEST(AccountsTest, "accounts")
#include "accounts.moc"
