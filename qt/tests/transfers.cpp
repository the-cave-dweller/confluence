// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#include "Transfers.h"

#include "Link.h"
#include "Peer.h"
#include "Tests.h"

#include <QSignalSpy>

class TransfersTest : public QObject
{
    Q_OBJECT
    std::unique_ptr<Peer> peer_;
    std::unique_ptr<Link> link_;
    std::unique_ptr<Transfers> transfers_;

    static QJsonObject transfer(const char *message, const char *state) { return {{"account", "a"}, {"chat", "c"}, {"message", message}, {"upload", false}, {"state", state}, {"done", 1}, {"total", 4}}; }
    QString state(const char *message) const { return transfers_->find("a", "c", message)["state"].toString(); }
    void say(const char *message, const char *state) { peer_->say({{"event", "transfer"}, {"transfer", transfer(message, state)}}); }
    void comeBack()
    {
        QSignalSpy greeted(link_.get(), &Link::greeted);
        peer_->leave();
        QTRY_VERIFY(!link_->up());
        peer_->listen();
        QVERIFY(greeted.wait());
    }

private Q_SLOTS:
    void init()
    {
        peer_ = std::make_unique<Peer>();
        peer_->transfers = {transfer("one", "running"), transfer("two", "waiting")};
        link_ = std::make_unique<Link>();
        transfers_ = std::make_unique<Transfers>(link_.get());
        link_->start();
        QTRY_COMPARE(state("one"), "running");
    }

    void cleanup()
    {
        transfers_.reset();
        link_.reset();
        peer_.reset();
    }

    void theyAreAskedForOnEveryConnection()
    {
        QCOMPARE(state("two"), "waiting");
        QCOMPARE(state("three"), "");
        QSignalSpy replaced(transfers_.get(), &Transfers::replaced);
        peer_->transfers = {transfer("three", "running")};
        comeBack();
        QTRY_COMPARE(state("three"), "running");
        // What the last connection told is over.
        QCOMPARE(state("one"), "");
        QVERIFY(replaced.size() >= 2);
        QCOMPARE(peer_->asked("list_transfers").size(), 2);
    }

    void oneThatIsOverIsForgotten()
    {
        QSignalSpy changed(transfers_.get(), &Transfers::changed);
        say("three", "running");
        QTRY_COMPARE(state("three"), "running");
        QCOMPARE(changed.last(), (QVariantList{"a", "c", "three"}));
        for (const char *end : {"done", "failed", "gone", "cancelled"}) {
            say("three", "waiting");
            QTRY_COMPARE(state("three"), "waiting");
            say("three", end);
            QTRY_COMPARE(state("three"), "");
        }
        QCOMPARE(state("one"), "running");
    }

    // Of a chat that has another id: the daemon goes on sending, and ends what
    // came in.
    void whatIsSentGoesOnInARenamedChat()
    {
        QJsonObject up = transfer("up", "running");
        up["upload"] = true;
        peer_->say({{"event", "transfer"}, {"transfer", up}});
        QTRY_COMPARE(state("up"), "running");
        transfers_->renamed({"a", "c"}, {"a", "d"});
        QCOMPARE(state("up"), "");
        QCOMPARE(transfers_->find("a", "d", "up")["chat"].toString(), "d");
        QCOMPARE(state("one"), "running");
        QVERIFY(transfers_->find("a", "d", "one").isEmpty());
        say("one", "cancelled");
        QTRY_COMPARE(state("one"), "");
    }

    void aDaemonWithoutThemIsNotAsked()
    {
        QVERIFY(transfers_->known());
        peer_->hello["features"] = QJsonArray{};
        comeBack();
        QTest::qWait(30);
        QVERIFY(!transfers_->known());
        QCOMPARE(state("one"), "");
        transfers_->cancel("a", "c", "one");
        QTest::qWait(30);
        QCOMPARE(peer_->asked("list_transfers").size(), 1);
        QCOMPARE(peer_->asked("cancel_transfer").size(), 0);
    }
};

CONFLUENCE_TEST(TransfersTest, "transfers")
#include "transfers.moc"
