// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#include "Link.h"

#include "Accounts.h"
#include "Peer.h"
#include "Tests.h"
#include "Texts.h"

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
    static QString notUnderstood(const QString &what) { return textWith("the background service gave an answer that is not understood: {}", what); }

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
        QTRY_COMPARE(ended_, QStringList{text("the background service went away")});
        ask("list_chats");
        QCOMPARE(ended_.last(), text("not connected to the background service"));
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
