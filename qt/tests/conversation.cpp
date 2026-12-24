// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#include "Conversation.h"

#include "Accounts.h"
#include "Link.h"
#include "Peer.h"
#include "Tests.h"
#include "Texts.h"

#include <QElapsedTimer>
#include <QSignalSpy>

// The conversation against a store kept here.
class ConversationTest : public QObject
{
    Q_OBJECT
    std::unique_ptr<Peer> peer_;
    std::unique_ptr<Link> link_;
    std::unique_ptr<Accounts> accounts_;
    std::unique_ptr<ChatList> chats_;
    std::unique_ptr<Conversation> chat_;
    QList<QJsonObject> store_; // oldest first
    // Replies that stand in for the usual ones, by method.
    QHash<QString, QJsonObject> instead_;
    QStringList toasts_;
    // What the composer does: the text in it, and how often some came back.
    QString entry_;
    int returns_ = 0;

    static QJsonObject error(const char *message) { return {{"reply", "error"}, {"message", message}}; }
    static QJsonObject chat(const char *id) { return {{"account", "a"}, {"id", id}, {"name", id}, {"kind", "direct"}}; }
    static QJsonObject message(const QString &id, qint64 time)
    {
        return {{"account", "a"}, {"chat", "ana"}, {"id", id}, {"ts", time}, {"sender_name", "Ana"}, {"content", QJsonObject{{"type", "text"}, {"body", id}}}};
    }
    static QJsonObject reported(const QJsonArray &messages) { return {{"event", "messages"}, {"account", "a"}, {"chat", "ana"}, {"messages", messages}}; }

    QJsonObject answer(const QString &method, const QJsonObject &request)
    {
        if (instead_.contains(method))
            return instead_[method];
        if (method == "get_messages") {
            QJsonArray out;
            qsizetype end = store_.size();
            while (!request["before"].isNull() && end > 0 && store_[end - 1]["ts"].toInteger() >= request["before"].toInteger())
                --end;
            const qsizetype from = std::max<qsizetype>(0, end - request["limit"].toInt());
            for (qsizetype i = from; i < end; ++i)
                out.append(store_[i]);
            return {{"reply", "messages"}, {"messages", out}, {"more", from > 0}};
        }
        if (method == "load_older")
            return {{"reply", "messages"}, {"messages", QJsonArray{}}, {"more", false}};
        return {{"reply", "ok"}};
    }

    // What is on screen, oldest first.
    QStringList shown() const
    {
        QStringList out;
        for (int row = chat_->rowCount(); row-- > 0;)
            out.append(chat_->index(row).data(Conversation::IdRole).toString());
        return out;
    }
    QStringList stored() const
    {
        QStringList out;
        for (const QJsonObject &m : store_)
            out.append(m["id"].toString());
        return out;
    }
    void fill(int count, const std::function<qint64(int)> &time)
    {
        store_.clear();
        for (int i = 0; i < count; ++i)
            store_.append(message(QStringLiteral("m%1").arg(i), time(i)));
    }
    void open(const char *id = "ana")
    {
        chat_->show(chat(id));
        QTRY_VERIFY(!chat_->loading());
    }
    // As the view does near the start of the messages: a page that did not
    // fill it is followed by a request for the next one.
    void follow()
    {
        connect(chat_.get(), &Conversation::paged, this, [this](bool asked) { chat_->loadOlder(asked); });
    }

private Q_SLOTS:
    void init()
    {
        store_.clear();
        instead_.clear();
        toasts_.clear();
        entry_.clear();
        returns_ = 0;
        Paging::restMs = 20;
        peer_ = std::make_unique<Peer>();
        peer_->answer = [this](const QString &method, const QJsonObject &request) { return answer(method, request); };
        link_ = std::make_unique<Link>();
        accounts_ = std::make_unique<Accounts>(link_.get());
        chats_ = std::make_unique<ChatList>(link_.get(), accounts_.get());
        chat_ = std::make_unique<Conversation>(link_.get(), accounts_.get(), chats_.get());
        connect(chat_.get(), &Conversation::toast, this, [this](const QString &text) { toasts_.append(text); });
        connect(chat_.get(), &Conversation::opened, this, [this] { entry_.clear(); });
        connect(chat_.get(), &Conversation::closed, this, [this] { entry_.clear(); });
        connect(chat_.get(), &Conversation::returned, this, [this] {
            entry_ = chat_->restored(entry_);
            ++returns_;
        });
        QSignalSpy greeted(link_.get(), &Link::greeted);
        link_->start();
        QVERIFY(greeted.wait());
    }

    void cleanup()
    {
        chat_.reset();
        chats_.reset();
        accounts_.reset();
        link_.reset();
        peer_.reset();
        Paging::restMs = 5'000;
    }

    // An album split by the edge of a page, and more of one time than a page.
    void everyMessageIsReached()
    {
        fill(150, [](int i) -> qint64 { return i >= 45 && i < 115 ? 45'000 : i * 1000; });
        open();
        QCOMPARE(shown().size(), 40);
        for (int pages = 0; pages < 10 && chat_->more(); ++pages) {
            chat_->loadOlder(true);
            QTRY_VERIFY(!chat_->loading());
        }
        QCOMPARE(shown(), stored());
        QVERIFY(toasts_.isEmpty());
    }

    void anOldMessageReportedDoesNotHideWhatLiesBetween()
    {
        fill(100, [](int i) -> qint64 { return i * 1000; });
        open();
        QSignalSpy received(chat_.get(), &Conversation::received);
        peer_->say(reported({store_[3], message("new", 200'000)}));
        QTRY_COMPARE(received.size(), 1);
        QCOMPARE(shown().size(), 41);
        QCOMPARE(shown().last(), "new");
        store_.append(message("new", 200'000));
        while (chat_->more()) {
            chat_->loadOlder(true);
            QTRY_VERIFY(!chat_->loading());
        }
        QCOMPARE(shown(), stored());
    }

    void whatIsReportedBeforeTheFirstPageIsAppliedAfterIt()
    {
        fill(3, [](int i) -> qint64 { return i * 1000; });
        instead_["get_messages"] = {};
        chat_->show(chat("ana"));
        QTRY_COMPARE(peer_->asked("get_messages").size(), 1);
        QJsonObject edited = store_[1];
        edited["edited"] = true;
        peer_->say(reported({edited, message("new", 9000)}));
        peer_->say({{"event", "message_removed"}, {"account", "a"}, {"chat", "ana"}, {"message", "m0"}});
        peer_->reply(peer_->idOf("get_messages"), {{"reply", "messages"}, {"messages", QJsonArray{store_[0], store_[1], store_[2]}}, {"more", false}});
        QTRY_COMPARE(shown(), QStringList({"m1", "m2", "new"}));
        QVERIFY(chat_->index(2).data(Conversation::EditedRole).toBool());
    }

    void aFailureIsSaidOnceAndDoesNotEndTheHistory()
    {
        fill(60, [](int i) -> qint64 { return i * 1000; });
        open();
        instead_["get_messages"] = error("no luck");
        for (int i = 0; i < 3; ++i) {
            chat_->loadOlder(true);
            QTRY_VERIFY(!chat_->loading());
        }
        QCOMPARE(peer_->asked("get_messages").size(), 4);
        QCOMPARE(toasts_, QStringList{"no luck"});
        QVERIFY(chat_->more());
        // Nothing is asked for by itself.
        QTest::qWait(100);
        QCOMPARE(peer_->asked("get_messages").size(), 4);

        instead_.clear();
        chat_->loadOlder(true);
        QTRY_COMPARE(shown(), stored());
    }

    // It cannot be scrolled to ask again.
    void aShortChatAsksAgainByItselfAFewTimes()
    {
        fill(2, [](int i) -> qint64 { return i * 1000; });
        instead_["load_older"] = error("the phone sleeps");
        chat_->show(chat("ana"));
        QTRY_COMPARE_WITH_TIMEOUT(peer_->asked("load_older").size(), 6, 10'000);
        QTRY_VERIFY(!chat_->loading());
        QTest::qWait(300);
        QCOMPARE(peer_->asked("load_older").size(), 6);
        QVERIFY(toasts_.isEmpty());
        QVERIFY(chat_->more());

        instead_.clear();
        chat_->loadOlder(false);
        QTRY_VERIFY(!chat_->loading());
        QCOMPARE(peer_->asked("load_older").size(), 7);
    }

    // The last page of the store is short, so the network is asked at once:
    // the user is still waiting for what he scrolled for.
    void whatFollowsAPageTheUserScrolledForIsTheUsersToo()
    {
        Paging::restMs = 200;
        fill(44, [](int i) -> qint64 { return i * 1000; });
        instead_["load_older"] = error("the phone sleeps");
        open();
        follow();
        QCOMPARE(shown().size(), 40);
        chat_->loadOlder(true);
        QTRY_COMPARE(toasts_, QStringList{"the phone sleeps"});
        QCOMPARE(shown(), stored());
        QCOMPARE(peer_->asked("load_older").size(), 1);
        // Not by itself, but as soon as the user scrolls after the rest.
        QTRY_VERIFY(!chat_->loading());
        QTest::qWait(300);
        QCOMPARE(peer_->asked("load_older").size(), 1);
        chat_->loadOlder(true);
        QTRY_COMPARE(peer_->asked("load_older").size(), 2);
        QTRY_VERIFY(!chat_->loading());
        QCOMPARE(toasts_.size(), 1);
        QVERIFY(chat_->more());
    }

    void scrollingInTheRestOfAnAutomaticTrySaysWhyAndShortensIt()
    {
        Paging::restMs = 300;
        fill(2, [](int i) -> qint64 { return i * 1000; });
        instead_["load_older"] = error("the phone sleeps");
        chat_->show(chat("ana"));
        // At 0, 1 and 3 rests; the next would be at 7.
        QTRY_COMPARE(peer_->asked("load_older").size(), 3);
        QTest::qWait(50);
        QVERIFY(toasts_.isEmpty());
        QElapsedTimer time;
        time.start();
        for (int i = 0; i < 3; ++i)
            chat_->loadOlder(true);
        QCOMPARE(toasts_, QStringList{"the phone sleeps"});
        QCOMPARE(peer_->asked("load_older").size(), 3);
        QTRY_COMPARE(peer_->asked("load_older").size(), 4);
        QVERIFY2(time.elapsed() < 800, qPrintable(QString::number(time.elapsed())));
        // From here on it goes as after any request of the user's.
        QTRY_VERIFY(!chat_->loading());
        QTest::qWait(500);
        QCOMPARE(peer_->asked("load_older").size(), 4);
        QCOMPARE(toasts_.size(), 1);
    }

    void afterTheFirstRestScrollingAsksAtOnce()
    {
        Paging::restMs = 100;
        fill(2, [](int i) -> qint64 { return i * 1000; });
        instead_["load_older"] = error("the phone sleeps");
        chat_->show(chat("ana"));
        QTRY_COMPARE(peer_->asked("load_older").size(), 6);
        // The last rest is twelve times the first.
        QTest::qWait(200);
        instead_.clear();
        QElapsedTimer time;
        time.start();
        chat_->loadOlder(true);
        QTRY_COMPARE(peer_->asked("load_older").size(), 7);
        QVERIFY2(time.elapsed() < 500, qPrintable(QString::number(time.elapsed())));
    }

    // It is told of the failure without scrolling again.
    void scrollingWhileAnAutomaticRequestIsOnItsWay()
    {
        fill(2, [](int i) -> qint64 { return i * 1000; });
        instead_["load_older"] = {};
        chat_->show(chat("ana"));
        QTRY_COMPARE(peer_->asked("load_older").size(), 1);
        chat_->loadOlder(true);
        QCOMPARE(peer_->asked("load_older").size(), 1);
        peer_->reply(peer_->idOf("load_older"), error("the phone sleeps"));
        QTRY_COMPARE(toasts_, QStringList{"the phone sleeps"});
    }

    void anotherChatIsNotAskedForWhatTheLastOneWas()
    {
        Paging::restMs = 100;
        fill(2, [](int i) -> qint64 { return i * 1000; });
        instead_["load_older"] = error("the phone sleeps");
        chat_->show(chat("ana"));
        QTRY_COMPARE(peer_->asked("load_older").size(), 1);
        QTest::qWait(20);
        // Its first page takes longer than what was left of the rest.
        instead_ = {{"get_messages", {}}};
        chat_->show(chat("other"));
        QTest::qWait(300);
        QVERIFY(chat_->loading());
        QCOMPARE(peer_->asked("get_messages").size(), 2);
        QCOMPARE(peer_->asked("load_older").size(), 1);
        // Nor does a chat that was closed go on.
        instead_ = {{"load_older", error("the phone sleeps")}};
        chat_->show(chat("ana"));
        QTRY_COMPARE(peer_->asked("load_older").size(), 2);
        QTest::qWait(20);
        chat_->close();
        QVERIFY(!chat_->loading());
        QTest::qWait(300);
        QCOMPARE(peer_->asked("load_older").size(), 2);
        QVERIFY(toasts_.isEmpty());
    }

    void aFirstPageThatFailsIsAskedForAgain()
    {
        fill(3, [](int i) -> qint64 { return i * 1000; });
        instead_["get_messages"] = error("busy");
        chat_->show(chat("ana"));
        QTRY_COMPARE(toasts_, QStringList{"busy"});
        instead_.clear();
        QTRY_COMPARE(shown(), stored());
    }

    void aTextThatIsNotTakenComesBack()
    {
        fill(3, [](int i) -> qint64 { return i * 1000; });
        open();
        chat_->replyTo("m1");
        const QVariantMap reply = chat_->reply();
        QCOMPARE(reply["id"], "m1");
        instead_["send_text"] = error("not now");
        QSignalSpy replying(chat_.get(), &Conversation::replying);
        chat_->sendText("  hello ");
        QVERIFY(chat_->reply().isEmpty());
        QTRY_COMPARE(entry_, "hello");
        QCOMPARE(toasts_, QStringList{"not now"});
        QCOMPARE(chat_->reply(), reply);
        // The entry takes the focus only when the user chose to reply.
        QCOMPARE(replying.size(), 0);
        QCOMPARE(peer_->asked("send_text").first()["reply_to"].toString(), "m1");
    }

    void aReplyChosenSinceStays()
    {
        fill(3, [](int i) -> qint64 { return i * 1000; });
        open();
        instead_["send_text"] = {};
        chat_->replyTo("m1");
        chat_->sendText("hello");
        QTRY_COMPARE(peer_->asked("send_text").size(), 1);
        chat_->replyTo("m2");
        peer_->reply(peer_->idOf("send_text"), error("not now"));
        QTRY_COMPARE(entry_, "hello");
        QCOMPARE(chat_->reply()["id"], "m2");
    }

    // The chat is still open, and something was written since.
    void severalTextsComeBackInTheOrderTheyWereSent_data()
    {
        QTest::addColumn<QList<int>>("refused");
        QTest::newRow("as they were sent") << QList<int>{0, 1, 2};
        QTest::newRow("the other way round") << QList<int>{2, 1, 0};
        QTest::newRow("mixed") << QList<int>{1, 2, 0};
        QTest::newRow("all at once, with the daemon") << QList<int>{};
    }
    void severalTextsComeBackInTheOrderTheyWereSent()
    {
        QFETCH(const QList<int>, refused);
        open();
        instead_["send_text"] = {};
        for (const char *body : {"one", "two", "three"})
            chat_->sendText(body);
        QTRY_COMPARE(peer_->asked("send_text").size(), 3);
        const qint64 first = peer_->idOf("send_text") - 2;
        entry_ = "written since";
        for (const int which : refused)
            peer_->reply(first + which, error("not now"));
        if (refused.isEmpty())
            peer_->leave();
        QTRY_COMPARE(returns_, 3);
        QCOMPARE(entry_, "one\ntwo\nthree\nwritten since");
    }

    void aTextThatCameBackAndWasChangedIsTheUsers()
    {
        open();
        instead_["send_text"] = {};
        chat_->sendText("one");
        chat_->sendText("two");
        QTRY_COMPARE(peer_->asked("send_text").size(), 2);
        const qint64 last = peer_->idOf("send_text");
        peer_->reply(last - 1, error("not now"));
        QTRY_COMPARE(entry_, "one");
        // Nothing of it is lost, nor there twice.
        entry_ = "one more";
        peer_->reply(last, error("not now"));
        QTRY_COMPARE(entry_, "two\none more");

        // Sent again, it is not in the entry any more.
        chat_->sendText(std::exchange(entry_, {}));
        QTRY_COMPARE(peer_->asked("send_text").size(), 3);
        peer_->reply(peer_->idOf("send_text"), error("not now"));
        QTRY_COMPARE(entry_, "two\none more");
    }

    // Of three, one is refused before the chat is left, one while it is, and
    // one after it was opened again.
    void textsThatComeBackAroundALeave()
    {
        open();
        instead_["send_text"] = {};
        for (const char *body : {"one", "two", "three"})
            chat_->sendText(body);
        QTRY_COMPARE(peer_->asked("send_text").size(), 3);
        const qint64 last = peer_->idOf("send_text");
        open("other");
        peer_->reply(last, error("not now"));
        peer_->reply(last - 2, error("not now"));
        QTRY_COMPARE(toasts_.size(), 2);
        QCOMPARE(returns_, 0);
        open();
        QCOMPARE(entry_, "one\nthree");
        peer_->reply(last - 1, error("not now"));
        QTRY_COMPARE(entry_, "one\ntwo\nthree");
    }

    void aTextOfAChatThatWasLeftWaitsThere()
    {
        fill(3, [](int i) -> qint64 { return i * 1000; });
        open();
        instead_["send_text"] = {};
        chat_->replyTo("m1");
        chat_->sendText("one");
        chat_->sendText("two");
        QTRY_COMPARE(peer_->asked("send_text").size(), 2);
        const qint64 last = peer_->idOf("send_text");
        open("other");
        peer_->reply(last - 1, error("not now"));
        peer_->reply(last, error("not now"));
        QTRY_COMPARE(toasts_.size(), 2);
        QCOMPARE(returns_, 0);

        // After the screen was told that the chat changed, which empties it.
        connect(chat_.get(), &Conversation::opened, this, [this] { QCOMPARE(returns_, 0); }, Qt::SingleShotConnection);
        open();
        QCOMPARE(entry_, "one\ntwo");
        QCOMPARE(chat_->reply()["id"], "m1");
        // Only once.
        open("other");
        open();
        QCOMPARE(returns_, 1);
        QCOMPARE(entry_, "");
        QVERIFY(chat_->reply().isEmpty());
    }

    void aTextSentWithoutTheDaemonComesBackAtOnce()
    {
        open();
        peer_->leave();
        QTRY_VERIFY(!link_->up());
        chat_->sendText("hello");
        QCOMPARE(entry_, "hello");
        QCOMPARE(toasts_.last(), text("not connected to the background service"));
        // Blank lines are not worth keeping; anything else is.
        entry_ = "\n ";
        chat_->sendText("again");
        QCOMPARE(entry_, "again");
        entry_ = "\nand more";
        chat_->sendText("hello");
        QCOMPARE(entry_, "hello\n\nand more");
    }

    void loadedAgainItLeavesTheComposerAlone()
    {
        fill(5, [](int i) -> qint64 { return i * 1000; });
        open();
        chat_->replyTo("m1");
        QSignalSpy opened(chat_.get(), &Conversation::opened), closed(chat_.get(), &Conversation::closed), reloaded(chat_.get(), &Conversation::reloaded);
        // What changed while the daemon was away, without a word.
        store_.removeFirst();
        store_[1]["edited"] = true;
        store_.append(message("new", 9000));
        instead_["get_messages"] = {};
        peer_->forget();
        chat_->reload();
        // What there was stays until the answer is here.
        QTRY_COMPARE(peer_->asked("get_messages").size(), 1);
        QCOMPARE(shown().size(), 5);
        instead_.clear();
        peer_->reply(peer_->idOf("get_messages"), answer("get_messages", peer_->asked("get_messages").first()));
        QTRY_COMPARE(shown(), stored());
        QCOMPARE(reloaded.size(), 1);
        QCOMPARE(opened.size() + closed.size(), 0);
        QCOMPARE(chat_->reply()["id"], "m1");
        QVERIFY(chat_->index(3).data(Conversation::EditedRole).toBool());
    }

    void openedAndClosedAreToldApart()
    {
        QSignalSpy opened(chat_.get(), &Conversation::opened), closed(chat_.get(), &Conversation::closed), reloaded(chat_.get(), &Conversation::reloaded);
        open();
        QCOMPARE(opened.size(), 1);
        chat_->close();
        QVERIFY(!chat_->isOpen());
        QCOMPARE(closed.size(), 1);
        chat_->close();
        chat_->reload();
        QCOMPARE(opened.size(), 1);
        QCOMPARE(closed.size(), 1);
        QCOMPARE(reloaded.size(), 0);
    }
};

CONFLUENCE_TEST(ConversationTest, "conversation")
#include "conversation.moc"
