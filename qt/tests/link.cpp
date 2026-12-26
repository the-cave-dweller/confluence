// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#include "Link.h"

#include "Accounts.h"
#include "Peer.h"
#include "Programs.h"
#include "Tests.h"
#include "Texts.h"

#include <QScopeGuard>
#include <QSignalSpy>

class LinkTest : public QObject
{
    Q_OBJECT
    std::unique_ptr<Peer> peer_;
    std::unique_ptr<Link> link_;
    // How the requests of `ask` ended: "ok" or the error.
    QStringList ended_;

    void ask(const QString &method)
    {
        link_->request({{"method", method}}, this, [this](const QJsonObject &reply, const QString &error) {
            ended_.append(error.isEmpty() ? reply["reply"].toString() : error);
        });
    }
    static QJsonObject hello(int version, const QString &daemon, const QStringList &features)
    {
        return {{"reply", "hello"}, {"version", version}, {"daemon", daemon}, {"features", QJsonArray::fromStringList(features)}};
    }
    // In English, as every error is until the user is told of it.
    static QString notUnderstood(const QString &what) { return QStringLiteral("the background service gave an answer that is not understood: ") + what; }

private Q_SLOTS:
    void init()
    {
        ended_.clear();
        peer_ = std::make_unique<Peer>();
        peer_->answer = [](const QString &, const QJsonObject &) { return QJsonObject(); };
        link_ = std::make_unique<Link>();
        QSignalSpy greeted(link_.get(), &Link::greeted);
        link_->start();
        QVERIFY(greeted.wait());
    }

    void cleanup()
    {
        link_.reset();
        peer_.reset();
        Link::holdMs = 15'000;
    }

    void itSaysWhatItUnderstandsOnEveryConnection()
    {
        QCOMPARE(peer_->asked("hello").size(), 1);
        QVERIFY(peer_->asked("hello").first()["understands"].isArray());
        QVERIFY(!link_->foreign());

        QSignalSpy greeted(link_.get(), &Link::greeted);
        peer_->hello["version"] = 2;
        peer_->leave();
        QTRY_VERIFY(!link_->up());
        peer_->listen();
        QVERIFY(greeted.wait());
        QCOMPARE(peer_->asked("hello").size(), 2);
        QVERIFY(link_->foreign());
    }

    void aDaemonOfAnotherVersionShowsInTheBanner()
    {
        Accounts accounts(link_.get());
        QCOMPARE(accounts.property("notice").toString(), "");
        QSignalSpy greeted(link_.get(), &Link::greeted);
        peer_->hello["version"] = 7;
        peer_->leave();
        QTRY_COMPARE(accounts.property("notice").toString(), text("Background service not reachable"));
        peer_->listen();
        QVERIFY(greeted.wait());
        QCOMPARE(accounts.property("notice").toString(), text("The background service is from another version of Confluence. Restart it or the device."));
    }

    // It has all that is needed, whatever its number.
    void whatADaemonCanDoIsKnownOnceItAnswered()
    {
        QVERIFY(link_->has("transfers") && link_->has("settings"));
        QVERIFY(!link_->has("something_new"));
        peer_->leave();
        QTRY_VERIFY(!link_->up());
        QVERIFY(!link_->has("transfers"));
    }

    void aDaemonOfAnotherVersionIsReplacedOnce()
    {
        using Standing = Link::Standing;
        const QString own = CONFLUENCE_VERSION;
        const QStringList all{"transfers"};
        const QJsonObject good = hello(1, own, all);
        QCOMPARE(Link::judge(good, 0, true), Standing::Fits);
        // Of this version by its number, but without what came since.
        const QJsonObject old = hello(1, own, {});
        QCOMPARE(Link::judge(old, 0, true), Standing::Replace);
        // Never during a call, nor without knowing whether there is one.
        QCOMPARE(Link::judge(old, 1, true), Standing::Unfit);
        QCOMPARE(Link::judge(old, std::nullopt, true), Standing::Unfit);
        // Another version that has all that is needed: worth replacing, not
        // worth a word when it cannot be.
        const QJsonObject near = hello(1, "0.0.1", all), foreign = hello(2, own, all);
        QCOMPARE(Link::judge(near, 0, true), Standing::Replace);
        QCOMPARE(Link::judge(near, 1, true), Standing::Fits);
        QCOMPARE(Link::judge(foreign, 0, true), Standing::Replace);
        // The next one is no better: nothing more is tried.
        QCOMPARE(Link::judge(old, 0, false), Standing::Unfit);
        QCOMPARE(Link::judge(foreign, 0, false), Standing::Unfit);
        QCOMPARE(Link::judge(near, 0, false), Standing::Fits);
        QCOMPARE(Link::judge(good, 0, false), Standing::Fits);
    }

    // As every test of this file has it: CONFLUENCE_KEEP_SERVICE is 1.
    void aDaemonToBeKeptIsNotReplaced()
    {
        QSignalSpy greeted(link_.get(), &Link::greeted);
        peer_->hello = hello(1, "0.0.1", {});
        peer_->leave();
        QTRY_VERIFY(!link_->up());
        peer_->listen();
        QVERIFY(greeted.wait());
        QVERIFY(link_->foreign());
        QCOMPARE(peer_->asked("quit").size() + peer_->asked("list_calls").size(), 0);
    }

    void anOldServiceIsAskedToQuitOnceAndNotDuringACall()
    {
        // What starts the next one leaves a line here instead.
        const QString started = QDir::homePath() + "/started";
        standIn("confluenced", "echo started >> \"$HOME/started\"\n");
        QVERIFY(!QFile::exists(QCoreApplication::applicationDirPath() + "/confluenced"));
        qputenv("CONFLUENCE_KEEP_SERVICE", "0");
        const auto back = qScopeGuard([] { qputenv("CONFLUENCE_KEEP_SERVICE", "1"); });
        link_ = std::make_unique<Link>();
        QJsonArray calls{QJsonObject{{"id", "c1"}}};
        peer_->answer = [&calls](const QString &method, const QJsonObject &) {
            return method == "list_calls" ? QJsonObject{{"reply", "calls"}, {"calls", calls}} : QJsonObject{{"reply", "ok"}};
        };
        peer_->hello = hello(1, "0.0.1", {});
        peer_->forget();

        QSignalSpy greeted(link_.get(), &Link::greeted);
        link_->start();
        QVERIFY(greeted.wait());
        QVERIFY(link_->foreign());
        QCOMPARE(peer_->asked("list_calls").size(), 1);
        QCOMPARE(peer_->asked("quit").size(), 0);

        // The call is over by the next connection.
        calls = {};
        peer_->leave();
        QTRY_VERIFY(!link_->up());
        peer_->listen();
        QTRY_COMPARE_WITH_TIMEOUT(peer_->asked("quit").size(), 1, 10'000);
        // Nobody is told of one that is about to go.
        QCOMPARE(greeted.size(), 1);
        QVERIFY(!link_->foreign());
        QFile::remove(started);
        peer_->leave();
        QTRY_VERIFY_WITH_TIMEOUT(QFile::exists(started), 10'000);

        // The new one is no better.
        peer_->listen();
        QTRY_COMPARE_WITH_TIMEOUT(greeted.size(), 2, 10'000);
        QVERIFY(link_->foreign());
        QTest::qWait(50);
        QCOMPARE(peer_->asked("quit").size(), 1);
    }

    void aReplyOfAnUnknownKindEndsItsRequest()
    {
        ask("mark_read");
        ask("focus");
        QTRY_COMPARE(peer_->asked("focus").size(), 1);
        peer_->reply(peer_->idOf("mark_read"), {{"reply", "something_new"}});
        QTRY_COMPARE(ended_, QStringList{notUnderstood("something_new")});
        // The other one goes on.
        peer_->reply(peer_->idOf("focus"), {{"reply", "ok"}});
        QTRY_COMPARE(ended_.size(), 2);
        QCOMPARE(ended_.last(), "ok");
    }

    // It would pass for an empty list.
    void aReplyToSomethingElseEndsItsRequest()
    {
        ask("list_chats");
        QTRY_COMPARE(peer_->asked("list_chats").size(), 1);
        peer_->reply(peer_->idOf("list_chats"), {{"reply", "ok"}});
        QTRY_COMPARE(ended_, QStringList{notUnderstood("ok")});
    }

    void aLineThatCannotBeReadEndsItsRequest()
    {
        ask("list_chats");
        ask("list_calls");
        QTRY_COMPARE(peer_->asked("list_calls").size(), 1);
        peer_->write(QStringLiteral(R"({"t":"res","id":%1,"body":{"reply":)").arg(peer_->idOf("list_chats")).toUtf8());
        QTRY_COMPARE(ended_.size(), 1);
        QVERIFY(ended_.first().startsWith(notUnderstood({})));
        // And one without a body.
        peer_->write(QJsonObject{{"t", "res"}, {"id", peer_->idOf("list_calls")}});
        QTRY_COMPARE(ended_.size(), 2);
        QVERIFY(ended_.last().startsWith(notUnderstood({})));
    }

    void anErrorWithoutAnIdEndsAllThatWait()
    {
        ask("list_chats");
        ask("list_calls");
        QTRY_COMPARE(peer_->asked("list_calls").size(), 1);
        peer_->reply(0, {{"reply", "error"}, {"message", "bad request"}});
        QTRY_COMPARE(ended_, QStringList({"bad request", "bad request"}));
    }

    void whatIsNotForAnyoneDisturbsNothing()
    {
        QSignalSpy events(link_.get(), &Link::event);
        ask("list_calls");
        QTRY_COMPARE(peer_->asked("list_calls").size(), 1);
        peer_->write(QByteArray("this is no JSON"));
        peer_->reply(9999, {{"reply", "something_new"}});
        peer_->say({{"event", "something_new"}});
        QTRY_COMPARE(events.size(), 1);
        QVERIFY(ended_.isEmpty());
        QVERIFY(link_->up());
        peer_->reply(peer_->idOf("list_calls"), {{"reply", "calls"}, {"calls", QJsonArray{}}});
        QTRY_COMPARE(ended_, QStringList{"calls"});
    }

    void requestsEndWithTheConnection()
    {
        ask("list_chats");
        QTRY_COMPARE(peer_->asked("list_chats").size(), 1);
        peer_->leave();
        QTRY_COMPARE(ended_, QStringList{"the background service went away"});
        ask("list_chats");
        QCOMPARE(ended_.last(), "not connected to the background service");
    }

    void requestsThatEndTogetherEndInTheirOrder()
    {
        QList<int> order, wanted;
        for (int i = 0; i < 50; ++i) {
            wanted.append(i);
            link_->request({{"method", "send_text"}}, this, [&order, i](const QJsonObject &, const QString &) { order.append(i); });
        }
        QTRY_COMPARE(peer_->asked("send_text").size(), 50);
        peer_->leave();
        QTRY_COMPARE(order, wanted);
    }

    void eventsWaitAndComeInOrder()
    {
        QStringList came;
        connect(link_.get(), &Link::event, this, [&](const QJsonObject &event) { came.append(event["event"].toString()); });
        link_->hold();
        ask("list_calls");
        QTRY_COMPARE(peer_->asked("list_calls").size(), 1);
        peer_->say({{"event", "one"}});
        peer_->say({{"event", "two"}});
        // Replies do not wait.
        peer_->reply(peer_->idOf("list_calls"), {{"reply", "calls"}});
        QTRY_COMPARE(ended_.size(), 1);
        QVERIFY(came.isEmpty());
        link_->release();
        QCOMPARE(came, QStringList({"one", "two"}));
        peer_->say({{"event", "three"}});
        QTRY_COMPARE(came.size(), 3);
    }

    void eventsDoNotWaitForGood()
    {
        QSignalSpy events(link_.get(), &Link::event), overdue(link_.get(), &Link::overdue);
        connect(link_.get(), &Link::overdue, this, [&] { QCOMPARE(events.size(), 0); });
        Link::holdMs = 100;
        link_->hold();
        peer_->say({{"event", "one"}});
        QTRY_COMPARE(events.size(), 1);
        QCOMPARE(overdue.size(), 1);
        // Handed on in time, nothing is overdue.
        link_->hold();
        link_->release();
        QTest::qWait(200);
        QCOMPARE(overdue.size(), 1);
    }

    void whatWaitedIsDroppedWithItsConnection()
    {
        QSignalSpy events(link_.get(), &Link::event);
        link_->hold();
        ask("list_calls");
        QTRY_COMPARE(peer_->asked("list_calls").size(), 1);
        peer_->say({{"event", "old"}});
        peer_->reply(peer_->idOf("list_calls"), {{"reply", "calls"}});
        QTRY_COMPARE(ended_.size(), 1);
        QSignalSpy greeted(link_.get(), &Link::greeted);
        peer_->leave();
        peer_->listen();
        QVERIFY(greeted.wait());
        link_->release();
        QCOMPARE(events.size(), 0);
    }
};

CONFLUENCE_TEST(LinkTest, "link")
#include "link.moc"
