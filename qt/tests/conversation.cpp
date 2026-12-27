// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#include "Conversation.h"

#include "Accounts.h"
#include "Gallery.h"
#include "Link.h"
#include "Peer.h"
#include "Tests.h"
#include "Texts.h"
#include "Transfers.h"

#include <QElapsedTimer>
#include <QImage>
#include <QSignalSpy>
#include <QTemporaryDir>

// The conversation against a store kept here.
class ConversationTest : public QObject
{
    Q_OBJECT
    std::unique_ptr<Peer> peer_;
    std::unique_ptr<Link> link_;
    std::unique_ptr<Accounts> accounts_;
    std::unique_ptr<ChatList> chats_;
    std::unique_ptr<Transfers> transfers_;
    std::unique_ptr<Conversation> chat_;
    QList<QJsonObject> store_; // oldest first
    // Replies that stand in for the usual ones, by method.
    QHash<QString, QJsonObject> instead_;
    QStringList toasts_;
    // What the button of the last one that failed does.
    Again again_;
    // What the composer does: the text in it, and how often some came back.
    QString entry_;
    int returns_ = 0;

    static QJsonObject error(const char *message) { return {{"reply", "error"}, {"message", message}}; }
    static QJsonObject chat(const char *id) { return {{"account", "a"}, {"id", id}, {"name", id}, {"kind", "direct"}}; }
    static QJsonObject message(const QString &id, qint64 time)
    {
        return {{"account", "a"}, {"chat", "ana"}, {"id", id}, {"ts", time}, {"sender_name", "Ana"}, {"content", QJsonObject{{"type", "text"}, {"body", id}}}};
    }
    // One with a file of a kind, as the daemon tells it.
    static QJsonObject media(const QString &id, const QString &kind, QJsonObject content = {})
    {
        QJsonObject out = message(id, 1000);
        content["type"] = "media";
        content["kind"] = kind;
        out["content"] = content;
        return out;
    }
    static QJsonObject transfer(const char *id, const char *state, int done = 0, QJsonValue total = {})
    {
        return {{"event", "transfer"}, {"transfer", QJsonObject{{"account", "a"}, {"chat", "ana"}, {"message", id}, {"upload", false}, {"state", state}, {"done", done}, {"total", total}}}};
    }
    QVariant shows(const QString &id, int role) const
    {
        for (int row = 0; row < chat_->rowCount(); ++row)
            if (chat_->index(row).data(Conversation::IdRole).toString() == id)
                return chat_->index(row).data(role);
        return {};
    }
    QString view(const QString &id) const { return shows(id, Conversation::ViewRole).toString(); }
    // A picture of an album, and those that share the bubble of a message.
    static QJsonObject part(const QString &id, int order, const QString &album = QStringLiteral("lake"), qint64 time = 2000)
    {
        QJsonObject out = media(id, "image");
        out["ts"] = time;
        out["order"] = order;
        out["album"] = album;
        return out;
    }
    QString parts(const QString &id, const char *of = "message") const
    {
        QStringList out;
        const QVariantList all = shows(id, Conversation::PartsRole).toList();
        for (const QVariant &one : all)
            out.append(one.toMap().value(of).toString());
        return out.join(' ');
    }
    // Which rows have no bubble of their own.
    QString joined() const
    {
        QStringList out;
        for (int row = chat_->rowCount(); row-- > 0;)
            if (chat_->index(row).data(Conversation::JoinedRole).toBool())
                out.append(chat_->index(row).data(Conversation::IdRole).toString());
        return out.join(' ');
    }
    // The network has another id for a chat, and maybe for its messages: the
    // daemon says so in three ways.
    void rename(const char *old, const char *now, const QString &prefix = {})
    {
        for (QJsonObject &one : store_) {
            one["chat"] = now;
            one["id"] = prefix + one["id"].toString();
        }
        QJsonObject about = chat(now);
        peer_->say({{"event", "chat_renamed"}, {"account", "a"}, {"old", old}, {"chat", about}});
        about["replaces"] = old;
        peer_->say({{"event", "chat"}, {"chat", about}});
        peer_->say({{"event", "chat_removed"}, {"account", "a"}, {"chat", old}});
    }
    void greetAs(const QStringList &features)
    {
        QSignalSpy greeted(link_.get(), &Link::greeted);
        peer_->hello["features"] = QJsonArray::fromStringList(features);
        peer_->leave();
        QTRY_VERIFY(!link_->up());
        peer_->listen();
        QVERIFY(greeted.wait());
        peer_->forget();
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
            for (qsizetype i = from; i < end; ++i) {
                QJsonObject one = store_[i];
                one["chat"] = request["chat"];
                out.append(one);
            }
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
    void write(const QString &text)
    {
        entry_ = text;
        chat_->setDraft(text);
    }
    static QStringList pages(const Gallery &gallery)
    {
        QStringList out;
        for (int row = 0; row < gallery.rowCount(); ++row)
            out.append(gallery.messageAt(row));
        return out;
    }
    // A file that is no picture.
    static QString keep(const QTemporaryDir &cache, const QString &name)
    {
        QFile file(cache.filePath(name));
        if (!file.open(QIODevice::WriteOnly) || file.write("words") != 5)
            qFatal("the test cannot write");
        return file.fileName();
    }
    // Where the messages begin that are new, in the list on screen.
    QString news() const
    {
        QStringList out;
        for (int row = 0; row < chat_->rowCount(); ++row)
            if (chat_->index(row).data(Conversation::NewsRole).toBool())
                out.append(chat_->index(row).data(Conversation::IdRole).toString());
        return out.join(' ');
    }
    static QJsonObject with(QJsonObject one, const char *key, const QJsonValue &value)
    {
        one[QLatin1String(key)] = value;
        return one;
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
        peer_->hello["features"] = QJsonArray{"transfers", "settings", "storage", "identity"};
        peer_->answer = [this](const QString &method, const QJsonObject &request) { return answer(method, request); };
        link_ = std::make_unique<Link>();
        accounts_ = std::make_unique<Accounts>(link_.get());
        chats_ = std::make_unique<ChatList>(link_.get(), accounts_.get());
        transfers_ = std::make_unique<Transfers>(link_.get());
        chat_ = std::make_unique<Conversation>(link_.get(), accounts_.get(), chats_.get(), transfers_.get());
        connect(chat_.get(), &Conversation::toast, this, [this](const QString &text) { toasts_.append(text); });
        connect(chat_.get(), &Conversation::failed, this, [this](const QString &text, const Again &again) {
            toasts_.append(text);
            again_ = again;
        });
        connect(chat_.get(), &Conversation::opened, this, [this] { write(chat_->draft()); });
        connect(chat_.get(), &Conversation::closed, this, [this] { write(chat_->draft()); });
        connect(chat_.get(), &Conversation::returned, this, [this] {
            write(chat_->restored(entry_));
            ++returns_;
        });
        QSignalSpy greeted(link_.get(), &Link::greeted);
        link_->start();
        QVERIFY(greeted.wait());
    }

    void cleanup()
    {
        chat_.reset();
        transfers_.reset();
        chats_.reset();
        accounts_.reset();
        link_.reset();
        peer_.reset();
        Paging::restMs = 5'000;
        Conversation::renameMs = 3'000;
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

    // Where the older messages would come in, and not in a passing note.
    void aFailureIsSaidInItsPlaceAndDoesNotEndTheHistory()
    {
        fill(60, [](int i) -> qint64 { return i * 1000; });
        open();
        instead_["get_messages"] = error("no luck");
        QCOMPARE(chat_->says(), QString());
        for (int i = 0; i < 3; ++i) {
            chat_->loadOlder(true);
            QTRY_VERIFY(!chat_->loading());
            QCOMPARE(chat_->says(), "failed");
        }
        QCOMPARE(peer_->asked("get_messages").size(), 4);
        QVERIFY(toasts_.isEmpty());
        QVERIFY(chat_->more());
        // Away from there nobody waits for them.
        chat_->setNearStart(false);
        QCOMPARE(chat_->says(), QString());
        chat_->setNearStart(true);
        QCOMPARE(chat_->says(), "failed");
        // Nothing is asked for by itself.
        QTest::qWait(100);
        QCOMPARE(peer_->asked("get_messages").size(), 4);

        instead_.clear();
        chat_->tryAgain();
        QTRY_COMPARE(shown(), stored());
        QCOMPARE(chat_->says(), QString());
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
        QCOMPARE(chat_->says(), "failed");
        QVERIFY(chat_->more() && !chat_->begins());

        instead_.clear();
        chat_->loadOlder(false);
        QTRY_VERIFY(!chat_->loading());
        QCOMPARE(peer_->asked("load_older").size(), 7);
        QCOMPARE(chat_->says(), QString());
        // What the network brought is in the store, which has nothing older.
        QVERIFY(!chat_->begins());
        chat_->loadOlder(false);
        QTRY_VERIFY(chat_->begins());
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
        QTRY_COMPARE(chat_->says(), "failed");
        QCOMPARE(shown(), stored());
        QCOMPARE(peer_->asked("load_older").size(), 1);
        // Not by itself, but as soon as the user scrolls after the rest.
        QTRY_VERIFY(!chat_->loading());
        QTest::qWait(300);
        QCOMPARE(peer_->asked("load_older").size(), 1);
        chat_->loadOlder(true);
        QTRY_COMPARE(peer_->asked("load_older").size(), 2);
        QTRY_VERIFY(!chat_->loading());
        QVERIFY(toasts_.isEmpty());
        QVERIFY(chat_->more());
    }

    void scrollingInTheRestOfAnAutomaticTryShortensIt()
    {
        Paging::restMs = 300;
        fill(2, [](int i) -> qint64 { return i * 1000; });
        instead_["load_older"] = error("the phone sleeps");
        chat_->show(chat("ana"));
        // At 0, 1 and 3 rests; the next would be at 7.
        QTRY_COMPARE(peer_->asked("load_older").size(), 3);
        QTest::qWait(50);
        QElapsedTimer time;
        time.start();
        for (int i = 0; i < 3; ++i)
            chat_->loadOlder(true);
        QCOMPARE(peer_->asked("load_older").size(), 3);
        QTRY_COMPARE(peer_->asked("load_older").size(), 4);
        QVERIFY2(time.elapsed() < 800, qPrintable(QString::number(time.elapsed())));
        // From here on it goes as after any request of the user's.
        QTRY_VERIFY(!chat_->loading());
        QTest::qWait(500);
        QCOMPARE(peer_->asked("load_older").size(), 4);
        QVERIFY(toasts_.isEmpty());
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

    // It is the user's from there on, and is not tried again by itself.
    void scrollingWhileAnAutomaticRequestIsOnItsWay()
    {
        fill(2, [](int i) -> qint64 { return i * 1000; });
        instead_["load_older"] = {};
        chat_->show(chat("ana"));
        QTRY_COMPARE(peer_->asked("load_older").size(), 1);
        chat_->loadOlder(true);
        QCOMPARE(peer_->asked("load_older").size(), 1);
        peer_->reply(peer_->idOf("load_older"), error("the phone sleeps"));
        QTRY_COMPARE(chat_->says(), "failed");
        QTRY_VERIFY(!chat_->loading());
        QTest::qWait(300);
        QCOMPARE(peer_->asked("load_older").size(), 1);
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
        QTRY_COMPARE(chat_->says(), "failed");
        QVERIFY(toasts_.isEmpty());
        instead_.clear();
        QTRY_COMPARE(shown(), stored());

        // By the user, before that would be tried again.
        Paging::restMs = 60'000;
        instead_["get_messages"] = error("busy");
        chat_->show(chat("other"));
        QTRY_COMPARE(chat_->says(), "failed");
        instead_.clear();
        chat_->tryAgain();
        QCOMPARE(chat_->says(), "loading");
        QTRY_COMPARE(shown(), stored());
        QCOMPARE(chat_->says(), QString());
    }

    // What came while the connection was away is missing then, whatever there
    // is before it.
    void theNewestThatDidNotComeAreAskedForAgain_data()
    {
        QTest::addColumn<int>("stored");
        QTest::newRow("nothing is older") << 5;
        QTest::newRow("there are older ones") << 100;
    }
    void theNewestThatDidNotComeAreAskedForAgain()
    {
        QFETCH(int, stored);
        const bool some = stored > Paging::PAGE;
        fill(stored, [](int i) -> qint64 { return i * 1000; });
        open();
        if (!some)
            chat_->loadOlder(true);
        QTRY_COMPARE(chat_->begins(), !some);
        instead_["get_messages"] = error("busy");
        chat_->reload();
        QTRY_COMPARE(chat_->says(), "failed");
        QCOMPARE(shown().size(), std::min(stored, Paging::PAGE));
        store_.append(message("missed", 900'000));
        // Neither the next failure nor older ones make up for them.
        chat_->tryAgain();
        QCOMPARE(chat_->says(), "loading");
        QTRY_COMPARE(chat_->says(), "failed");
        instead_.clear();
        if (some) {
            chat_->loadOlder(true);
            QTRY_VERIFY(!chat_->loading());
            QCOMPARE(shown().first(), "m20");
            QCOMPARE(chat_->says(), "failed");
        }
        chat_->tryAgain();
        QTRY_COMPARE(shown().last(), "missed");
        QCOMPARE(chat_->says(), QString());
        // From there on it is about the older ones again.
        if (!some)
            return;
        peer_->forget();
        instead_["get_messages"] = error("busy");
        chat_->loadOlder(true);
        QTRY_COMPARE(chat_->says(), "failed");
        instead_.clear();
        chat_->tryAgain();
        QTRY_COMPARE(chat_->says(), QString());
        QVERIFY(!peer_->asked("get_messages").last()["before"].isNull());
    }

    // The network of a chat that was cleared here alone has it all, and none
    // of it is shown again.
    void whatNobodySeesIsNotAskedForWithoutEnd()
    {
        instead_["load_older"] = {{"reply", "messages"}, {"messages", QJsonArray{}}, {"more", true}};
        follow();
        chat_->show(chat("ana"));
        QTRY_COMPARE(chat_->says(), "empty");
        QTest::qWait(200);
        QCOMPARE(peer_->asked("load_older").size(), places::FRUITLESS);
        QVERIFY(!chat_->more() && !chat_->begins());

        // One that is emptied while it is open does not ask at all.
        store_ = {message("m0", 1000)};
        instead_.remove("load_older");
        open("ana");
        QTRY_VERIFY(chat_->begins());
        instead_["load_older"] = {{"reply", "messages"}, {"messages", QJsonArray{}}, {"more", true}};
        peer_->forget();
        store_.clear();
        peer_->say({{"event", "message_removed"}, {"account", "a"}, {"chat", "ana"}, {"message", "m0"}});
        QTRY_COMPARE(chat_->says(), "empty");
        QTest::qWait(100);
        QVERIFY(peer_->asked("load_older").isEmpty());
        // What is written goes in it like in any other.
        peer_->say(reported({message("hello", 2000)}));
        QTRY_COMPARE(shown(), QStringList{"hello"});
        QCOMPARE(chat_->says(), QString());
    }

    // Loading is only said when it takes its time.
    void aLongWaitIsSaid()
    {
        fill(3, [](int i) -> qint64 { return i * 1000; });
        instead_["get_messages"] = {};
        QElapsedTimer time;
        time.start();
        chat_->show(chat("ana"));
        QCOMPARE(chat_->says(), QString());
        QTRY_COMPARE(chat_->says(), "loading");
        QVERIFY2(time.elapsed() >= places::LATE_MS, qPrintable(QString::number(time.elapsed())));
        // The next one has waited for nothing yet.
        time.start();
        chat_->show(chat("other"));
        QCOMPARE(chat_->says(), QString());
        QTRY_COMPARE(chat_->says(), "loading");
        QVERIFY2(time.elapsed() >= places::LATE_MS, qPrintable(QString::number(time.elapsed())));
        chat_->close();
        QCOMPARE(chat_->says(), QString());
    }

    void theNewOnesBeginWhereItWasLeft()
    {
        fill(60, [](int i) -> qint64 { return i * 1000; });
        store_[57]["outgoing"] = true;
        QSignalSpy found(chat_.get(), &Conversation::newsFound);
        chat_->show(with(chat("ana"), "unread", 4));
        QTRY_VERIFY(!chat_->loading());
        // My own one in between is none of them.
        QCOMPARE(news(), "m55");
        QCOMPARE(found.size(), 1);
        QCOMPARE(found.first().first().toInt(), 4);

        // What comes while it is looked at changes nothing there.
        QSignalSpy came(chat_.get(), &Conversation::came);
        peer_->say(reported({message("new", 90'000)}));
        QTRY_COMPARE(came.size(), 1);
        QCOMPARE(news(), "m55");
        // Nor does one of my own from another device count as something new.
        peer_->say(reported({with(message("mine", 91'000), "outgoing", true)}));
        QTRY_COMPARE(shown().last(), "mine");
        QCOMPARE(came.size(), 1);
        // The first of them is taken back: the next one is it.
        peer_->say({{"event", "message_removed"}, {"account", "a"}, {"chat", "ana"}, {"message", "m55"}});
        QTRY_COMPARE(news(), "m56");
        // The answer to them is one that knows of them.
        chat_->sendText("hello");
        QTRY_COMPARE(news(), "");

        // The next time there is nothing new.
        open();
        QCOMPARE(news(), "");
        QCOMPARE(found.size(), 1);
    }

    void moreThatAreNewThanAPageHas()
    {
        fill(300, [](int i) -> qint64 { return i * 1000; });
        chat_->show(with(chat("ana"), "unread", 50));
        QTRY_VERIFY(!chat_->loading());
        QCOMPARE(peer_->asked("get_messages").last()["limit"].toInt(), 60);
        QCOMPARE(shown().size(), 60);
        QCOMPARE(news(), "m250");

        // They begin before all that is loaded: it is known once that is.
        chat_->show(with(chat("ana"), "unread", 220));
        QTRY_VERIFY(!chat_->loading());
        QCOMPARE(shown().size(), 200);
        QCOMPARE(news(), "");
        peer_->say(reported({message("new", 900'000)}));
        QTRY_COMPARE(shown().size(), 201);
        chat_->loadOlder(true);
        QTRY_COMPARE(news(), "m80");
        // There are not so many: the first there is.
        fill(5, [](int i) -> qint64 { return i * 1000; });
        chat_->show(with(chat("ana"), "unread", 9));
        QTRY_COMPARE(news(), "m0");
    }

    // Only some of them are stored, and the network brings the others: it
    // reports them, or they come with the next page of the store.
    void theNewOnesThatAreFurtherBackMoveTheLine_data()
    {
        QTest::addColumn<bool>("reported");
        QTest::newRow("reported") << true;
        QTest::newRow("in the store") << false;
    }
    void theNewOnesThatAreFurtherBackMoveTheLine()
    {
        QFETCH(bool, reported);
        fill(4, [](int i) -> qint64 { return (i + 10) * 1000; });
        instead_["load_older"] = {};
        QSignalSpy found(chat_.get(), &Conversation::newsFound), moved(chat_.get(), &Conversation::newsMoved);
        chat_->show(with(chat("ana"), "unread", 6));
        // All that is here is new.
        QTRY_COMPARE(news(), "m0");
        QTRY_COMPARE(peer_->asked("load_older").size(), 1);
        QCOMPARE(found.size(), 1);
        QVERIFY(moved.isEmpty());

        const QList<QJsonObject> older{message("o0", 1000), message("o1", 2000), message("o2", 3000)};
        store_ = older + store_;
        if (reported) {
            peer_->say(ConversationTest::reported({older[0], older[1], older[2]}));
            QTRY_COMPARE(shown().size(), 7);
        }
        follow();
        peer_->reply(peer_->idOf("load_older"), {{"reply", "messages"}, {"messages", QJsonArray{}}, {"more", false}});
        QTRY_COMPARE(shown().size(), 7);
        QCOMPARE(news(), "o1");
        QCOMPARE(found.size(), 1);
        QCOMPARE(moved.size(), 1);
        QCOMPARE(moved.first().first().toInt(), 5);
        // Once all are found it stays there.
        peer_->say(ConversationTest::reported({message("new", 90'000)}));
        QTRY_COMPARE(shown().size(), 8);
        QCOMPARE(news(), "o1");
        QCOMPARE(moved.size(), 1);
    }

    // Of a chat without anything stored, all of them come from the network. They
    // are reported like those that somebody writes just now, and are not.
    void theNewOnesOfAChatThatHadNothingStored()
    {
        instead_["load_older"] = {};
        QSignalSpy came(chat_.get(), &Conversation::came), moved(chat_.get(), &Conversation::newsMoved);
        chat_->show(with(with(chat("ana"), "unread", 2), "last_ts", 3000));
        QTRY_COMPARE(peer_->asked("load_older").size(), 1);
        peer_->say(reported({message("o0", 1000), message("o1", 2000), message("o2", 3000)}));
        QTRY_COMPARE(shown().size(), 3);
        QCOMPARE(news(), "o1");
        QCOMPARE(moved.size(), 1);
        QVERIFY(came.isEmpty());
        peer_->say(reported({message("new", 4000)}));
        QTRY_COMPARE(came.size(), 1);
        QCOMPARE(news(), "o1");
    }

    // The conversation of a phone is out of sight behind the list.
    void whatCameOutOfSightIsMarked()
    {
        fill(5, [](int i) -> qint64 { return i * 1000; });
        chat_->show(with(chat("ana"), "unread", 1));
        QTRY_COMPARE(news(), "m4");
        chat_->outOfSight();
        QCOMPARE(news(), "");
        QSignalSpy found(chat_.get(), &Conversation::newsFound);
        peer_->say(reported({message("new-1", 9000), message("new-2", 9001)}));
        QTRY_COMPARE(shown().size(), 7);
        chat_->comeBack(2);
        QCOMPARE(news(), "new-1");
        QCOMPARE(found.size(), 1);
        chat_->comeBack(0);
        QCOMPARE(news(), "new-1");
    }

    // The line is over the album, whichever part was the first new one.
    void theNewOnesBeginWithAnAlbum()
    {
        store_ = {message("before", 1000), part("p0", 0), part("p1", 1), part("p2", 2), message("after", 3000)};
        chat_->show(with(chat("ana"), "unread", 3));
        QTRY_COMPARE(news(), "p0");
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
        QCOMPARE(toasts_, QStringList{text("Could not send the message")});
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
        write("written since");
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
        write("one more");
        peer_->reply(last, error("not now"));
        QTRY_COMPARE(entry_, "two\none more");

        // Sent again, it is not in the entry any more.
        const QString again = entry_;
        write({});
        chat_->sendText(again);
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
        // Only once: from here on it is what stands in the entry, and stays
        // with its chat as such.
        open("other");
        QCOMPARE(entry_, "");
        QVERIFY(chat_->reply().isEmpty());
        open();
        QCOMPARE(returns_, 1);
        QCOMPARE(entry_, "one\ntwo");
        QCOMPARE(chat_->reply()["id"], "m1");
        write({});
        open("other");
        open();
        QCOMPARE(entry_, "");
        // What was to be answered waits without a word as well.
        QCOMPARE(chat_->reply()["id"], "m1");
        chat_->replyTo({});
        open("other");
        open();
        QVERIFY(chat_->reply().isEmpty());
    }

    void whatIsBeingWrittenStaysWithItsChat()
    {
        fill(3, [](int i) -> qint64 { return i * 1000; });
        open();
        write("for ana");
        chat_->writing(true);
        chat_->replyTo("m2");
        open("bea");
        QCOMPARE(entry_, "");
        QVERIFY(chat_->reply().isEmpty());
        // Nobody writes in a chat that was left.
        QTRY_COMPARE(peer_->asked("typing").size(), 2);
        QCOMPARE(peer_->asked("typing").last()["chat"], "ana");
        QCOMPARE(peer_->asked("typing").last()["active"].toBool(), false);
        write(" \n");
        open();
        QCOMPARE(entry_, "for ana");
        QCOMPARE(chat_->reply()["id"], "m2");
        // Blank lines are not worth keeping.
        open("bea");
        QCOMPARE(entry_, "");
        // Closed, as when it is left on a narrow window, it is the same.
        chat_->close();
        QCOMPARE(entry_, "");
        open();
        QCOMPARE(entry_, "for ana");
        // It goes with its chat.
        chats_->replace({chat("ana")});
        peer_->say({{"event", "chat_removed"}, {"account", "a"}, {"chat", "ana"}});
        QTRY_VERIFY(!chat_->isOpen());
        QCOMPARE(entry_, "");
        open();
        QCOMPARE(entry_, "");
    }

    void nothingIsSentToAGroupThatWasLeft()
    {
        fill(2, [](int i) -> qint64 { return i * 1000; });
        open();
        write("on my way");
        chat_->replyTo("m1");
        QJsonObject about = chat("ana");
        about["membership"] = "left";
        peer_->say({{"event", "chat"}, {"chat", about}});
        QTRY_VERIFY(!chat_->writes());
        chat_->sendText("on my way");
        chat_->sendSticker("wave");
        QTest::qWait(30);
        QVERIFY(peer_->asked("send_text").isEmpty() && peer_->asked("send_sticker").isEmpty());
        // What was written waits, with what it answers.
        QCOMPARE(chat_->draft(), "on my way");
        QCOMPARE(chat_->reply()["id"], "m1");
        // A member again, it goes.
        peer_->say({{"event", "chat"}, {"chat", chat("ana")}});
        QTRY_VERIFY(chat_->writes());
        chat_->sendText("on my way");
        QTRY_COMPARE(peer_->asked("send_text").size(), 1);
        QCOMPARE(peer_->asked("send_text").first()["reply_to"], "m1");
    }

    // One that is emptied goes and is back at once.
    void aChatThatIsEmptiedStaysOpen()
    {
        fill(3, [](int i) -> qint64 { return i * 1000; });
        open();
        write("half a word");
        chat_->replyTo("m1");
        chats_->replace({chat("ana")});
        store_.clear();
        const auto loads = peer_->asked("get_messages").size();
        QSignalSpy closed(chat_.get(), &Conversation::closed);
        peer_->say({{"event", "chat_removed"}, {"account", "a"}, {"chat", "ana"}});
        peer_->say({{"event", "chat"}, {"chat", chat("ana")}});
        QTRY_COMPARE(peer_->asked("get_messages").size(), loads + 1);
        QTest::qWait(ChatList::goneMs + 100);
        QVERIFY(chat_->isOpen() && closed.isEmpty());
        QCOMPARE(entry_, "half a word");
        // There is nothing to answer any more.
        QVERIFY(shown().isEmpty() && chat_->reply().isEmpty());
        // Without its account it is gone at once.
        peer_->say({{"event", "account_removed"}, {"account", "a"}});
        QTRY_COMPARE_WITH_TIMEOUT(closed.size(), 1, ChatList::goneMs / 2);
    }

    // The same for what was written in one that was left.
    void whatIsWrittenStaysInAChatThatIsEmptied()
    {
        const auto refill = [this] { fill(3, [](int i) -> qint64 { return i * 1000; }); };
        const auto empty = [this](bool back) {
            store_.clear();
            peer_->say({{"event", "chat_removed"}, {"account", "a"}, {"chat", "ana"}});
            if (back)
                peer_->say({{"event", "chat"}, {"chat", chat("ana")}});
            QTest::qWait(ChatList::goneMs + 100);
        };
        chats_->replace({chat("ana"), chat("bea")});
        refill();
        open();
        write("half a word");
        chat_->replyTo("m1");
        open("bea");
        empty(true);
        open();
        QCOMPARE(entry_, "half a word");
        QVERIFY(chat_->reply().isEmpty());

        // A text that was not taken meanwhile.
        write({});
        instead_["send_text"] = {};
        chat_->sendText("one");
        QTRY_COMPARE(peer_->asked("send_text").size(), 1);
        open("bea");
        peer_->reply(peer_->idOf("send_text"), error("not now"));
        QTRY_COMPARE(toasts_.size(), 1);
        empty(true);
        open();
        QCOMPARE(entry_, "one");

        // What was made of a message is a text of its own without it.
        refill();
        write({});
        open("bea");
        open();
        chat_->edit("m2");
        write("changed");
        open("bea");
        empty(true);
        open();
        QVERIFY(!chat_->editing());
        QCOMPARE(entry_, "changed");

        // One that does not come back takes it along.
        open("bea");
        empty(false);
        open();
        QCOMPARE(entry_, "");
    }

    // One is given back and stands in the entry when the chat is left, and the
    // one before it only after that.
    void whatCameBackKeepsItsOrderAroundALeave()
    {
        open();
        instead_["send_text"] = {};
        chat_->sendText("one");
        chat_->sendText("two");
        QTRY_COMPARE(peer_->asked("send_text").size(), 2);
        const qint64 last = peer_->idOf("send_text");
        peer_->reply(last, error("not now"));
        QTRY_COMPARE(entry_, "two");
        write("two\nand more");
        open("other");
        peer_->reply(last - 1, error("not now"));
        QTRY_COMPARE(toasts_.size(), 2);
        open();
        QCOMPARE(entry_, "one\ntwo\nand more");
    }

    void whatGoesToAnotherChatLeavesTheListAlone()
    {
        open("other");
        QSignalSpy sent(chat_.get(), &Conversation::sent);
        QStringList done;
        const auto deliver = [&](const char *chat) {
            chat_->deliver({{"method", "send_media"}, {"account", "a"}, {"chat", chat}, {"media", QJsonObject{}}}, [&done](const QString &error) { done.append(error); });
        };
        deliver("ana");
        QCOMPARE(sent.size(), 0);
        deliver("other");
        QCOMPARE(sent.size(), 1);
        QTRY_COMPARE(done, (QStringList{{}, {}}));
        // The answer that never comes is one that says no.
        instead_["send_media"] = {};
        deliver("ana");
        QTRY_COMPARE(peer_->asked("send_media").size(), 3);
        peer_->leave();
        QTRY_COMPARE(done.size(), 3);
        QVERIFY(!done.last().isEmpty());
    }

    void aRecordingThatIsNotTakenComesBack()
    {
        open();
        QSignalSpy refused(chat_.get(), &Conversation::recordingRefused);
        const QJsonObject media{{"kind", "voice"}, {"path", "/tmp/voice.ogg"}};
        chat_->sendRecording("a", "ana", media);
        QTRY_COMPARE(peer_->asked("send_media").size(), 1);
        QTest::qWait(30);
        QCOMPARE(refused.size(), 0);
        instead_["send_media"] = error("not now");
        chat_->sendRecording("a", "bea", media);
        QTRY_COMPARE(refused.size(), 1);
        QCOMPARE(refused.first(), (QVariantList{"a", "bea", media}));
        QCOMPARE(toasts_, QStringList{text("Could not send the file")});
    }

    // The daemon decides what is downloaded; showing a message asks nothing.
    void whatIsShownIsNotAskedFor()
    {
        store_ = {media("photo", "image"), media("sticker", "sticker"), media("voice", "voice"), media("clip", "video"), media("paper", "file")};
        open();
        QJsonObject other = media("other", "image");
        other["ts"] = 2000;
        peer_->say(reported({other}));
        QTRY_COMPARE(chat_->rowCount(), 6);
        QTest::qWait(30);
        QCOMPARE(peer_->asked("fetch_media").size(), 0);
        for (const QString &id : shown())
            QCOMPARE(view(id), "remote");
    }

    // What was sent together has one bubble, in the row of the first of it.
    void anAlbumIsInTheRowOfItsFirstPart()
    {
        store_ = {message("before", 1000), part("a1", 1), part("a2", 2), part("a3", 3), message("after", 3000), part("b1", 1, "town", 4000), part("b2", 2, "town", 4000)};
        QJsonObject content = store_[2]["content"].toObject();
        content["caption"] = "The lake";
        store_[2]["content"] = content;
        open();
        QCOMPARE(chat_->rowCount(), 7);
        QCOMPARE(parts("a1"), "a1 a2 a3");
        QCOMPARE(parts("b1"), "b1 b2");
        QCOMPARE(joined(), "a2 a3 b2");
        // Only the one that has the bubble speaks for all.
        QCOMPARE(shows("a1", Conversation::BodyRole), "The lake");
        QCOMPARE(shows("a2", Conversation::BodyRole), "The lake");
        QCOMPARE(shows("a3", Conversation::BodyRole), "");
        QCOMPARE(parts("a1", "body"), " The lake ");
        QCOMPARE(parts("a1", "fileState"), "remote remote remote");
        for (const char *id : {"before", "a2", "after"})
            QCOMPARE(parts(id), "");
        // It has the day, which it began with.
        QVERIFY(!shows("before", Conversation::DayRole).toString().isEmpty());
        QCOMPARE(shows("a1", Conversation::DayRole), "");
    }

    void aPartThatComesLaterJoinsItsAlbum()
    {
        store_ = {message("before", 1000), part("a1", 1), part("a4", 4), message("after", 3000)};
        open();
        QCOMPARE(parts("a1"), "a1 a4");
        QSignalSpy changes(chat_.get(), &Conversation::dataChanged);
        const auto told = [&changes](int row, int role) {
            for (const QList<QVariant> &one : std::as_const(changes))
                if (const auto roles = one[2].value<QList<int>>(); one[0].toModelIndex().row() <= row && one[1].toModelIndex().row() >= row && (roles.isEmpty() || roles.contains(role)))
                    return true;
            return false;
        };
        peer_->say(reported({part("a3", 3), part("a2", 2)}));
        QTRY_COMPARE(chat_->rowCount(), 6);
        QCOMPARE(shown(), QStringList({"before", "a1", "a2", "a3", "a4", "after"}));
        QCOMPARE(parts("a1"), "a1 a2 a3 a4");
        QVERIFY(told(4, Conversation::PartsRole));
        // One before the first takes the bubble.
        changes.clear();
        peer_->say(reported({part("a0", 0)}));
        QTRY_COMPARE(parts("a0"), "a0 a1 a2 a3 a4");
        QCOMPARE(joined(), "a1 a2 a3 a4");
        QVERIFY(told(4, Conversation::JoinedRole) && told(5, Conversation::PartsRole));
        // It is deleted, and another in the middle.
        changes.clear();
        for (const char *id : {"a0", "a2"})
            peer_->say({{"event", "message_removed"}, {"account", "a"}, {"chat", "ana"}, {"message", id}});
        QTRY_COMPARE(parts("a1"), "a1 a3 a4");
        QCOMPARE(joined(), "a3 a4");
        QVERIFY(told(3, Conversation::PartsRole));
        // What was deleted for everyone is no file, and parts the rest.
        QJsonObject revoked = part("a3", 3);
        revoked["content"] = QJsonObject{{"type", "deleted"}};
        peer_->say(reported({revoked}));
        QTRY_COMPARE(joined(), "");
        QCOMPARE(parts("a1") + parts("a3") + parts("a4"), "");
    }

    // A text can come between two parts, and be deleted.
    void whatComesBetweenTwoPartsPartsTheAlbum()
    {
        store_ = {message("before", 1000), part("a1", 1), part("a2", 2), part("a3", 5), part("a4", 6)};
        open();
        QCOMPARE(parts("a1"), "a1 a2 a3 a4");
        QJsonObject between = message("wow", 2000);
        between["order"] = 4;
        peer_->say(reported({between}));
        QTRY_COMPARE(parts("a1"), "a1 a2");
        QCOMPARE(parts("a3"), "a3 a4");
        QCOMPARE(joined(), "a2 a4");
        peer_->say({{"event", "message_removed"}, {"account", "a"}, {"chat", "ana"}, {"message", "wow"}});
        QTRY_COMPARE(parts("a1"), "a1 a2 a3 a4");
        QCOMPARE(joined(), "a2 a3 a4");
    }

    void anAlbumCutByAPageIsWholeWithTheNextOne()
    {
        fill(30, [](int i) { return 1000 + i; });
        for (int i = 0; i < 6; ++i)
            store_.append(part(QStringLiteral("a%1").arg(i), i));
        for (int i = 0; i < 37; ++i)
            store_.append(message(QStringLiteral("n%1").arg(i), 3000 + i));
        open();
        QCOMPARE(parts("a3"), "a3 a4 a5");
        chat_->loadOlder(false);
        QTRY_COMPARE(parts("a0"), "a0 a1 a2 a3 a4 a5");
        QCOMPARE(joined(), "a1 a2 a3 a4 a5");
        QTRY_COMPARE(shown(), stored());
    }

    void theBubbleOfAnAlbumSaysWhatBecameOfAllOfIt()
    {
        const auto mine = [](QJsonObject message, const char *status) {
            message["outgoing"] = true;
            message["status"] = status;
            return message;
        };
        greetAs({"transfers", "resend"});
        QJsonObject waits = mine(part("local-3", 3), "pending");
        waits["send"] = QJsonObject{{"phase", "waiting"}, {"code", "offline"}};
        store_ = {mine(part("a1", 1), "read"), mine(part("a2", 2), "delivered"), waits};
        store_[0]["reactions"] = QJsonArray{QJsonObject{{"emoji", "👍"}, {"count", 1}, {"mine", false}}};
        store_[1]["reactions"] = QJsonArray{QJsonObject{{"emoji", "👍"}, {"count", 1}, {"mine", true}}};
        store_[1]["edited"] = true;
        store_[1]["reply_to"] = "asked";
        store_[1]["reply"] = QJsonObject{{"sender_name", "Bea"}, {"text", "Photos?"}};
        open();
        QCOMPARE(shows("a1", Conversation::StatusRole), "pending");
        QCOMPARE(shows("a2", Conversation::StatusRole), "delivered");
        QCOMPARE(shows("a1", Conversation::WaitRole), text("Waiting for connection"));
        QCOMPARE(shows("a1", Conversation::EditedRole), true);
        QCOMPARE(shows("a1", Conversation::QuotedRole), true);
        const QVariantList given = shows("a1", Conversation::ReactionsRole).toList();
        QCOMPARE(given.size(), 1);
        QCOMPARE(given[0].toMap()["count"].toInt(), 2);
        QCOMPARE(given[0].toMap()["mine"].toBool(), true);
        // One was not sent: that is what counts, and it can be tried again.
        QJsonObject failed = mine(part("local-3", 3), "failed");
        failed["error"] = "too large";
        peer_->say(reported({failed}));
        QTRY_COMPARE(shows("a1", Conversation::StatusRole), "failed");
        QCOMPARE(shows("a1", Conversation::ProblemRole), daemonText("too large"));
        QCOMPARE(shows("a1", Conversation::RetryRole), true);
        QCOMPARE(parts("a1", "retry"), "false false true");
        // It leaves, under a name of its own.
        QJsonObject sent = mine(part("a3", 3), "read");
        sent["replaces"] = "local-3";
        peer_->say(reported({sent, mine(part("a2", 2), "read")}));
        QTRY_COMPARE(shows("a1", Conversation::StatusRole), "read");
        QCOMPARE(parts("a1"), "a1 a2 a3");
        QCOMPARE(shows("a1", Conversation::RetryRole), false);
    }

    // The file of each part comes by itself, and its bubble hears of it.
    void aPartOfAnAlbumShowsHowItsFileComes()
    {
        store_ = {part("a1", 1), part("a2", 2)};
        open();
        QSignalSpy changes(chat_.get(), &Conversation::dataChanged);
        peer_->say(transfer("a2", "running", 90, 200));
        QTRY_COMPARE(parts("a1", "fileState"), "remote downloading");
        QCOMPARE(parts("a1", "percent"), "-1 45");
        QCOMPARE(view("a1"), "remote");
        bool told = false;
        for (const QList<QVariant> &one : std::as_const(changes))
            told |= one[0].toModelIndex().row() == 1 && one[2].value<QList<int>>().contains(Conversation::PartsRole);
        QVERIFY(told);
        instead_["fetch_media"] = {};
        chat_->touch("a1");
        QCOMPARE(parts("a1", "fileState"), "waiting downloading");
    }

    void aJumpToAPartGoesToTheRowOfItsAlbum()
    {
        store_ = {message("before", 1000), part("a1", 1), part("a2", 2), part("a3", 3), message("after", 3000)};
        open();
        QSignalSpy reached(chat_.get(), &Conversation::reached);
        for (const char *id : {"a3", "a2", "a1"}) {
            chat_->reach(id);
            QTRY_COMPARE(reached.size(), 1);
            QCOMPARE(reached.takeFirst(), QVariantList({3, "a1"}));
        }
        chat_->reach("after");
        QCOMPARE(reached.takeFirst(), QVariantList({0, "after"}));
    }

    // The better copy of a picture takes the place of the usual one, which is
    // seen until then.
    void aBetterCopyTakesTheRowOfThePicture()
    {
        const QTemporaryDir cache;
        const QString usual = cache.filePath("usual.png"), better = cache.filePath("better.png");
        QImage(8, 4, QImage::Format_RGB32).save(usual);
        QImage(16, 8, QImage::Format_RGB32).save(better);
        store_ = {media("photo", "image", {{"path", usual}, {"quality", "standard"}}), message("after", 2000)};
        open();
        Gallery gallery(link_.get(), chat_.get());
        QCOMPARE(gallery.open("photo"), 0);
        const int quality = gallery.roleNames().key("quality");
        QCOMPARE(gallery.index(0).data(quality), "standard");
        QSignalSpy came(chat_.get(), &Conversation::rowsInserted), went(chat_.get(), &Conversation::rowsRemoved);
        // There is one: it has the mark before its file is here.
        peer_->say(reported({media("photo", "image", {{"path", usual}, {"quality", "hd"}})}));
        QTRY_COMPARE(shows("photo", Conversation::QualityRole), "hd");
        peer_->say(transfer("photo", "running", 90, 200));
        peer_->say(reported({message("later", 3000)}));
        QTRY_COMPARE(chat_->rowCount(), 3);
        QCOMPARE(view("photo"), "here");
        QCOMPARE(gallery.index(0).data(Conversation::ViewRole), "here");
        // A tap opens what there is, and stops nothing.
        QSignalSpy viewer(chat_.get(), &Conversation::viewerWanted);
        chat_->touch("photo");
        QCOMPARE(viewer.size(), 1);
        QVERIFY(QFile::remove(usual));
        peer_->say(reported({media("photo", "image", {{"path", better}, {"quality", "hd"}})}));
        peer_->say(transfer("photo", "done"));
        QTRY_COMPARE(shows("photo", Conversation::PathRole), better);
        QCOMPARE(shows("photo", Conversation::WidthRole), 16);
        QCOMPARE(view("photo"), "here");
        QCOMPARE(gallery.index(0).data(Conversation::PathRole), better);
        QCOMPARE(gallery.index(0).data(quality), "hd");
        QCOMPARE(came.size(), 1);
        QCOMPARE(went.size(), 0);
        QCOMPARE(peer_->asked("cancel_transfer").size(), 0);
    }

    void aRenamedChatKeepsTheOpenConversation()
    {
        fill(70, [](int i) -> qint64 { return i * 1000; });
        open();
        chat_->loadOlder(true);
        QTRY_COMPARE(chat_->rowCount(), 70);
        write("half a text");
        chat_->replyTo("m69");
        peer_->forget();
        QSignalSpy opened(chat_.get(), &Conversation::opened), closed(chat_.get(), &Conversation::closed), reloaded(chat_.get(), &Conversation::reloaded),
            reset(chat_.get(), &Conversation::modelReset), went(chat_.get(), &Conversation::rowsRemoved), followed(chat_.get(), &Conversation::followed);
        rename("ana", "otto");
        QTRY_COMPARE(followed.size(), 1);
        QCOMPARE(chat_->chat(), "otto");
        QCOMPARE(chat_->name(), "otto");
        QVERIFY(chat_->is("a", "ana") && chat_->is("a", "otto") && !chat_->is("a", "bea"));
        QCOMPARE(shown(), stored());
        // As many as there were, and once.
        QCOMPARE(peer_->asked("get_messages").size(), 1);
        QCOMPARE(peer_->asked("get_messages")[0]["chat"].toString(), "otto");
        QCOMPARE(peer_->asked("get_messages")[0]["limit"].toInt(), 70);
        // It is not gone, neither now nor in a while.
        QTest::qWait(ChatList::goneMs + 200);
        QVERIFY(chat_->isOpen());
        QCOMPARE(QList({opened.size(), closed.size(), reloaded.size(), reset.size(), went.size()}), QList<qsizetype>({0, 0, 0, 0, 0}));
        QCOMPARE(entry_, "half a text");
        QCOMPARE(chat_->draft(), "half a text");
        QCOMPARE(chat_->reply()["id"].toString(), "m69");
        // What comes and what goes is of the one it is now.
        QJsonObject event = reported({message("new", 90'000)});
        event["chat"] = "otto";
        peer_->say(event);
        QTRY_COMPARE(shown().last(), "new");
        chat_->sendText("there");
        QTRY_COMPARE(peer_->asked("send_text").size(), 1);
        QCOMPARE(peer_->asked("send_text")[0]["chat"].toString(), "otto");
        QCOMPARE(peer_->asked("send_text")[0]["reply_to"].toString(), "m69");
        // Once more, and back.
        rename("otto", "ana");
        QTRY_COMPARE(followed.size(), 2);
        QCOMPARE(chat_->chat(), "ana");
        QVERIFY(chat_->is("a", "otto"));
    }

    // They are the ones that are on the list, with what the user does with them.
    void messagesWithOtherIdsAreTheSameOnes()
    {
        const QTemporaryDir cache;
        const QString picture = cache.filePath("picture.png");
        QImage(8, 4, QImage::Format_RGB32).save(picture);
        fill(3, [](int i) -> qint64 { return 5000 + i * 1000; });
        store_[2]["outgoing"] = true;
        store_.prepend(media("photo", "image", {{"path", picture}}));
        open();
        Gallery gallery(link_.get(), chat_.get());
        QCOMPARE(gallery.open("photo"), 0);
        write("later");
        chat_->edit("m2");
        QSignalSpy came(chat_.get(), &Conversation::rowsInserted), went(chat_.get(), &Conversation::rowsRemoved), followed(chat_.get(), &Conversation::followed),
            told(chat_.get(), &Conversation::renumbered);
        rename("ana", "otto", "g");
        QTRY_COMPARE(followed.size(), 1);
        QCOMPARE(shown(), QStringList({"gphoto", "gm0", "gm1", "gm2"}));
        QCOMPARE(came.size() + went.size(), 0);
        QCOMPARE(gallery.shown(), "gphoto");
        QCOMPARE(pages(gallery), QStringList{"gphoto"});
        QCOMPARE(told.size(), 1);
        QCOMPARE(told[0][0].toJsonObject()["messages"].toArray().size(), 4);
        // A menu that was open, and the message that is being changed.
        QCOMPARE(chat_->menuOf(QStringLiteral("m1"))["message"].toString(), "gm1");
        QVERIFY(chat_->editing());
        chat_->sendText("changed");
        QTRY_COMPARE(peer_->asked("edit_message").size(), 1);
        QCOMPARE(peer_->asked("edit_message")[0]["message"].toString(), "gm2");
        QCOMPARE(peer_->asked("edit_message")[0]["chat"].toString(), "otto");
        // What is said of one that was looked for, too.
        QSignalSpy reached(chat_.get(), &Conversation::reached);
        chat_->reach("gm0");
        QTRY_COMPARE(reached.size(), 1);
    }

    // Of the chat that it was, some messages may have come that are not here
    // yet, and others may be gone.
    void whatIsNotThereUnderTheOtherIdGoes()
    {
        fill(5, [](int i) -> qint64 { return i * 1000; });
        open();
        store_.removeAt(1);
        store_.insert(3, message("between", 3500));
        QSignalSpy followed(chat_.get(), &Conversation::followed);
        rename("ana", "otto");
        QTRY_COMPARE(followed.size(), 1);
        QCOMPARE(shown(), QStringList({"m0", "m2", "m3", "between", "m4"}));
    }

    void whatWasOnItsWayToARenamedChatComesBackToIt_data()
    {
        QTest::addColumn<bool>("before");
        QTest::newRow("the download ends before the daemon tells of it") << true;
        QTest::newRow("it ends after that") << false;
    }
    void whatWasOnItsWayToARenamedChatComesBackToIt()
    {
        QFETCH(const bool, before);
        store_ = {message("m", 500), media("voice", "voice")};
        open();
        for (const char *method : {"send_text", "send_media", "fetch_media"})
            instead_[method] = {};
        chat_->sendText("lost");
        QTRY_COMPARE(peer_->asked("send_text").size(), 1);
        const qint64 text = peer_->idOf("send_text");
        chat_->sendRecording("a", "ana", {{"kind", "voice"}});
        QTRY_COMPARE(peer_->asked("send_media").size(), 1);
        const qint64 recording = peer_->idOf("send_media");
        chat_->touch("voice");
        QTRY_COMPARE(peer_->asked("fetch_media").size(), 1);
        const qint64 file = peer_->idOf("fetch_media");
        QCOMPARE(view("voice"), "waiting");
        QSignalSpy refused(chat_.get(), &Conversation::recordingRefused);
        // The daemon ends the download: it is asked for once more.
        if (before)
            peer_->reply(file, error("Cancelled"));
        rename("ana", "otto");
        QTRY_COMPARE(chat_->chat(), "otto");
        for (const qint64 id : {text, recording})
            peer_->reply(id, error("no luck"));
        QTRY_COMPARE(entry_, "lost");
        QTRY_COMPARE(refused.size(), 1);
        QCOMPARE(refused[0][1].toString(), "otto");
        if (!before)
            peer_->reply(file, error("Cancelled"));
        QTRY_COMPARE(peer_->asked("fetch_media").size(), 2);
        QCOMPARE(peer_->asked("fetch_media")[1]["chat"].toString(), "otto");
        QCOMPARE(view("voice"), "waiting");
        peer_->reply(peer_->idOf("fetch_media"), {{"reply", "ok"}});
        QTRY_COMPARE(view("voice"), "remote");
        // A recording that ends only now is of that conversation as well.
        chat_->sendRecording("a", "ana", {{"kind", "voice"}});
        QTRY_COMPARE(peer_->asked("send_media").size(), 2);
        QCOMPARE(peer_->asked("send_media")[1]["chat"].toString(), "otto");
    }

    // Its message may have another id too, which is known once it is in.
    void aFileIsAskedForAgainByTheIdItsMessageHasNow_data()
    {
        QTest::addColumn<bool>("before");
        QTest::addColumn<bool>("open");
        QTest::newRow("it ended before, on screen") << true << true;
        QTest::newRow("it ended after, on screen") << false << true;
        QTest::newRow("it ended before, not on screen") << true << false;
        QTest::newRow("it ended after, not on screen") << false << false;
    }
    void aFileIsAskedForAgainByTheIdItsMessageHasNow()
    {
        QFETCH(const bool, before);
        QFETCH(const bool, open);
        store_ = {media("clip", "video")};
        this->open();
        instead_["fetch_media"] = {};
        QStringList done;
        if (open)
            chat_->touch("clip");
        else
            chat_->bring({"a", "luis"}, "clip", [&done](const QString &error) { done.append(error); });
        QTRY_COMPARE(peer_->asked("fetch_media").size(), 1);
        const qint64 file = peer_->idOf("fetch_media");
        if (before)
            peer_->reply(file, error("Cancelled"));
        rename(open ? "ana" : "luis", "otto", open ? "g" : "");
        QTRY_COMPARE(chats_->calledNow({"a", open ? "ana" : "luis"}), ChatKey("a", "otto"));
        if (open) {
            QTRY_COMPARE(shown(), QStringList{"gclip"});
            QCOMPARE(view("gclip"), "waiting");
        }
        if (!before)
            peer_->reply(file, error("Cancelled"));
        QTRY_COMPARE(peer_->asked("fetch_media").size(), 2);
        QCOMPARE(peer_->asked("fetch_media")[1]["chat"].toString(), "otto");
        QCOMPARE(peer_->asked("fetch_media")[1]["message"].toString(), open ? "gclip" : "clip");
        QVERIFY(done.isEmpty());
        if (!open) {
            peer_->reply(peer_->idOf("fetch_media"), {{"reply", "ok"}});
            QTRY_COMPARE(done, QStringList{QString()});
            return;
        }
        // It opens when it comes, as it was touched.
        const QTemporaryDir cache;
        QSignalSpy viewer(chat_.get(), &Conversation::viewerWanted);
        QJsonObject come = reported({media("gclip", "video", {{"path", keep(cache, "clip.webm")}})});
        come["chat"] = "otto";
        peer_->say(come);
        peer_->reply(peer_->idOf("fetch_media"), {{"reply", "ok"}});
        QTRY_COMPARE(viewer.size(), 1);
        QCOMPARE(viewer[0][0].toString(), "gclip");
        QTRY_COMPARE(view("gclip"), "here");
        QTest::qWait(30);
        QCOMPARE(peer_->asked("fetch_media").size(), 2);
    }

    // The daemon ends downloads for other reasons too, and so does the user.
    void aDownloadThatEndedIsNotAskedForWithoutARename()
    {
        Conversation::renameMs = 200;
        store_ = {media("voice", "voice")};
        open();
        instead_["fetch_media"] = {};
        QStringList done;
        chat_->bring({"a", "ana"}, "voice", [&done](const QString &error) { done.append(error); });
        QTRY_COMPARE(peer_->asked("fetch_media").size(), 1);
        peer_->reply(peer_->idOf("fetch_media"), error("Cancelled"));
        QTest::qWait(50);
        QVERIFY(done.isEmpty());
        QCOMPARE(view("voice"), "waiting");
        QTRY_COMPARE(done, QStringList{"Cancelled"});
        QCOMPARE(view("voice"), "remote");
        rename("ana", "otto");
        QTRY_COMPARE(chat_->chat(), "otto");
        QTRY_VERIFY(!chat_->loading());

        // The user stops one that is on its way, and one that ended a moment
        // ago.
        Conversation::renameMs = 3'000;
        for (const bool ended : {false, true}) {
            peer_->forget();
            done.clear();
            chat_->bring(chat_->key(), "voice", [&done](const QString &error) { done.append(error); });
            QTRY_COMPARE(peer_->asked("fetch_media").size(), 1);
            if (ended) {
                peer_->reply(peer_->idOf("fetch_media"), error("Cancelled"));
                QTest::qWait(50);
            }
            QCOMPARE(view("voice"), "waiting");
            chat_->touch("voice");
            if (!ended)
                peer_->reply(peer_->idOf("fetch_media"), error("Cancelled"));
            QTRY_COMPARE(done, QStringList{"Cancelled"});
            QCOMPARE(view("voice"), "remote");
            rename(ended ? "olaf" : "otto", ended ? "oda" : "olaf");
            QTRY_COMPARE(chat_->chat(), ended ? "oda" : "olaf");
            QTRY_VERIFY(!chat_->loading());
            QCOMPARE(peer_->asked("fetch_media").size(), 1);
        }
        QVERIFY(toasts_.isEmpty());
    }

    // One that knows of no other ids ends it for good.
    void anOlderDaemonEndsADownloadForGood()
    {
        greetAs({"transfers"});
        store_ = {media("voice", "voice")};
        open();
        instead_["fetch_media"] = error("Cancelled");
        chat_->touch("voice");
        QTRY_COMPARE_WITH_TIMEOUT(view("voice"), "remote", 1'000);
    }

    // Of two that are one now, the other had many that came later. What is read
    // stays on the list, however much lies after it.
    void whatIsReadStaysOnTheListOfARenamedChat()
    {
        fill(40, [](int i) -> qint64 { return i * 1000; });
        open();
        QSignalSpy went(chat_.get(), &Conversation::rowsRemoved), followed(chat_.get(), &Conversation::followed), paged(chat_.get(), &Conversation::paged);
        for (int i = 0; i < 45; ++i)
            store_.append(message(QStringLiteral("b%1").arg(i), 100'000 + i * 1000));
        rename("ana", "otto", "g");
        QTRY_COMPARE(followed.size(), 1);
        QCOMPARE(shown(), stored());
        QCOMPARE(went.size(), 0);
        QVERIFY(!chat_->loading());
        QCOMPARE(paged.size(), 1);
    }

    // The daemon gives 500 at most at a time.
    void aLongListOfARenamedChatStaysWhole()
    {
        fill(620, [](int i) -> qint64 { return i * 1000; });
        open();
        while (chat_->rowCount() < 620) {
            chat_->loadOlder(true);
            QTRY_VERIFY(!chat_->loading());
        }
        // Two are gone, one of them the oldest.
        store_.removeAt(300);
        store_.removeFirst();
        peer_->answer = [this](const QString &method, const QJsonObject &request) {
            QJsonObject asked = request;
            if (method == "get_messages")
                asked["limit"] = std::clamp(request["limit"].toInt(), 1, 500);
            return answer(method, asked);
        };
        peer_->forget();
        QSignalSpy went(chat_.get(), &Conversation::rowsRemoved), followed(chat_.get(), &Conversation::followed);
        rename("ana", "otto");
        QTRY_COMPARE(followed.size(), 1);
        QCOMPARE(shown(), stored());
        QCOMPARE(went.size(), 2);
        QCOMPARE(peer_->asked("get_messages").size(), 2);
        // What is told while the pages come is applied after them.
        instead_["get_messages"] = {};
        rename("otto", "ana");
        QTRY_COMPARE(chat_->chat(), "ana");
        peer_->say(reported({message("new", 900'000)}));
        QTest::qWait(30);
        QVERIFY(!shown().contains("new"));
        instead_.clear();
        const QJsonObject first = answer("get_messages", {{"chat", "ana"}, {"before", QJsonValue::Null}, {"limit", 500}});
        peer_->reply(peer_->idOf("get_messages"), first);
        QTRY_COMPARE(shown().last(), "new");
        QCOMPARE(shown().size(), 619);
    }

    // Not without end: what lies too far back comes with its page again, and so
    // does what the daemon cannot give now.
    void theListOfARenamedChatHasNoGaps_data()
    {
        QTest::addColumn<int>("newer");
        QTest::addColumn<bool>("fails");
        QTest::newRow("too many in between") << 1200 << false;
        QTest::newRow("a page that does not come") << 60 << true;
    }
    void theListOfARenamedChatHasNoGaps()
    {
        QFETCH(const int, newer);
        QFETCH(const bool, fails);
        fill(50, [](int i) -> qint64 { return i * 1000; });
        open();
        for (int i = 0; i < newer; ++i)
            store_.append(message(QStringLiteral("b%1").arg(i), 100'000 + i * 1000));
        if (fails)
            peer_->answer = [this](const QString &method, const QJsonObject &request) {
                return method == "get_messages" && !request["before"].isNull() ? error("busy") : answer(method, request);
            };
        QSignalSpy followed(chat_.get(), &Conversation::followed);
        rename("ana", "otto");
        QTRY_COMPARE_WITH_TIMEOUT(followed.size(), 1, 20'000);
        QTRY_VERIFY(!chat_->loading());
        QCOMPARE(toasts_, fails ? QStringList{text("Could not load the messages")} : QStringList());
        QCOMPARE(shown(), stored().mid(store_.size() - chat_->rowCount()));
        QVERIFY(shown().first().startsWith('b') && chat_->more());
        // What is older comes as ever.
        peer_->answer = [this](const QString &method, const QJsonObject &request) { return answer(method, request); };
        const int rows = chat_->rowCount();
        chat_->loadOlder(true);
        QTRY_VERIFY(!chat_->loading());
        QVERIFY(chat_->rowCount() > rows);
        QCOMPARE(shown(), stored().mid(store_.size() - chat_->rowCount()));
    }

    // Messages of the group and of what it became can have the same ids.
    void anIdCanBeAnotherMessageInTheRenamedChat()
    {
        fill(3, [](int i) -> qint64 { return i * 1000; });
        store_[1]["outgoing"] = true;
        open();
        chat_->replyTo("m2");
        const auto grow = [this] {
            for (int i = 0; i < 60; ++i) {
                QJsonObject own = message(QStringLiteral("m%1").arg(i), 100'000 + i * 1000);
                own["outgoing"] = true;
                store_.append(own);
            }
        };
        QSignalSpy followed(chat_.get(), &Conversation::followed);
        // The names are those of the group until it says so.
        for (QJsonObject &one : store_)
            one["id"] = "g" + one["id"].toString();
        grow();
        rename("ana", "otto");
        QTRY_COMPARE(followed.size(), 1);
        QCOMPARE(shown(), stored());
        QTRY_COMPARE(chat_->reply()["id"].toString(), "gm2");
        chat_->sendText("yes");
        QTRY_COMPARE(peer_->asked("send_text").size(), 1);
        QCOMPARE(peer_->asked("send_text")[0]["reply_to"].toString(), "gm2");
    }

    void whatWasLeftInARenamedChatWaitsThere()
    {
        store_ = {message("m", 1000)};
        open("luis");
        write("for Luis");
        chat_->replyTo("m");
        open("bea");
        QCOMPARE(entry_, "");
        rename("luis", "otto");
        QTRY_COMPARE(chats_->calledNow({"a", "luis"}), ChatKey("a", "otto"));
        QCOMPARE(chat_->chat(), "bea");
        open("otto");
        QCOMPARE(entry_, "for Luis");
        QCOMPARE(chat_->reply()["id"].toString(), "m");
        // Of two that are one now, what was written in both.
        open("eva");
        write("for Eva");
        open("bea");
        rename("eva", "otto");
        QTRY_COMPARE(chats_->calledNow({"a", "eva"}), ChatKey("a", "otto"));
        open("otto");
        QCOMPARE(entry_, "for Eva\nfor Luis");
    }

    // A group that becomes another one gives its messages other ids. What was
    // left there is about the same ones, also those that are not loaded.
    void whatWasLeftNamesItsMessageByTheIdItHasNow_data()
    {
        QTest::addColumn<QString>("prefix");
        QTest::addColumn<int>("newer");
        QTest::newRow("another id") << "g" << 0;
        QTest::newRow("another id, far back") << "g" << 60;
        QTest::newRow("the same id, far back") << "" << 60;
    }
    void whatWasLeftNamesItsMessageByTheIdItHasNow()
    {
        QFETCH(const QString, prefix);
        QFETCH(const int, newer);
        store_ = {message("m", 1000), message("n", 2000)};
        store_[0]["order"] = 7;
        store_[1]["outgoing"] = true;
        const QList<QJsonObject> all = store_;
        const auto begin = [&](const char *chat) {
            store_ = all;
            open(chat);
        };
        const auto move = [&](const char *old, const char *now) {
            open("bea");
            // It is the same one, although somebody changed it.
            store_[0]["content"] = QJsonObject{{"type", "text"}, {"body", "Changed"}};
            for (int i = 0; i < newer; ++i)
                store_.append(message(QStringLiteral("b%1").arg(i), 100'000 + i * 1000));
            rename(old, now, prefix);
            QTRY_COMPARE(chats_->calledNow({"a", old}), ChatKey("a", now));
            open(now);
        };

        // What was being answered.
        begin("luis");
        write("for Luis");
        chat_->replyTo("m");
        move("luis", "otto");
        QCOMPARE(entry_, "for Luis");
        QTRY_COMPARE(chat_->reply()["id"].toString(), prefix + "m");
        chat_->sendText("for Luis");
        QTRY_COMPARE(peer_->asked("send_text").size(), 1);
        QCOMPARE(peer_->asked("send_text")[0]["reply_to"].toString(), prefix + "m");

        // What was being changed.
        begin("eva");
        chat_->edit("n");
        write("changed");
        move("eva", "olga");
        QVERIFY(chat_->editing());
        QCOMPARE(entry_, "changed");
        QTest::qWait(50);
        chat_->sendText("changed");
        QTRY_COMPARE(peer_->asked("edit_message").size(), 1);
        QCOMPARE(peer_->asked("edit_message")[0]["message"].toString(), prefix + "n");

        // A text that is refused after that, or before.
        for (const bool early : {false, true}) {
            begin(early ? "ivan" : "noor");
            instead_["send_text"] = {};
            chat_->replyTo("m");
            chat_->sendText("lost");
            QTRY_COMPARE(peer_->asked("send_text").size(), early ? 3 : 2);
            const qint64 text = peer_->idOf("send_text");
            if (early) {
                open("bea");
                peer_->reply(text, error("no luck"));
                QTRY_COMPARE(toasts_.size(), 2);
            }
            move(early ? "ivan" : "noor", early ? "iris" : "nora");
            if (!early)
                peer_->reply(text, error("no luck"));
            QTRY_COMPARE(entry_, "lost");
            QTRY_COMPARE(chat_->reply()["id"].toString(), prefix + "m");
        }
    }

    // It was deleted meanwhile, or another one is called so now.
    void whatWasLeftIsATextWithoutItsMessage()
    {
        connect(chat_.get(), &Conversation::rewritten, this, [this](const QString &text) { write(text); });
        store_ = {message("m", 1000), message("n", 2000)};
        store_[1]["outgoing"] = true;
        const QList<QJsonObject> all = store_;
        open("luis");
        write("for Luis");
        chat_->replyTo("m");
        open("eva");
        write("before");
        chat_->edit("n");
        write("changed");
        open("bea");
        store_ = {message("m", 5000), message("n", 6000)};
        rename("luis", "otto");
        rename("eva", "olga");
        QTRY_COMPARE(chats_->calledNow({"a", "eva"}), ChatKey("a", "olga"));
        open("otto");
        QTRY_VERIFY(chat_->reply().isEmpty());
        QCOMPARE(entry_, "for Luis");
        open("olga");
        QTRY_VERIFY(!chat_->editing());
        QCOMPARE(entry_, "changed\nbefore");
        chat_->sendText(entry_);
        QTRY_COMPARE(peer_->asked("send_text").size(), 1);
        QCOMPARE(peer_->asked("edit_message").size(), 0);
        // On screen by then.
        store_ = all;
        write({});
        open("ana");
        chat_->edit("n");
        write("changed too");
        store_.removeLast();
        rename("ana", "ines");
        QTRY_VERIFY(!chat_->editing());
        QCOMPARE(entry_, "changed too");
    }

    // Luis turns out to be Ana, whose conversation is open, or the other way
    // round.
    void whatWasLeftGoesOnInTheOpenOneThatItIsNow()
    {
        store_ = {message("m", 1000), message("n", 2000)};
        open("luis");
        write("for Luis");
        open("ana");
        write("for Ana");
        rename("luis", "ana");
        QTRY_COMPARE(entry_, "for Luis\nfor Ana");
        QCOMPARE(chat_->chat(), "ana");
        // The entry has the text of a message that is being changed: the rest
        // comes after that.
        open("eva");
        write("for Eva");
        open("ana");
        chat_->edit("n");
        rename("eva", "ana");
        QTRY_COMPARE(chats_->calledNow({"a", "eva"}), ChatKey("a", "ana"));
        QVERIFY(chat_->editing());
        QString back;
        connect(chat_.get(), &Conversation::rewritten, this, [&back](const QString &text) { back = text; });
        chat_->leaveBar();
        QCOMPARE(back, "for Luis\nfor Eva\nfor Ana");
        // His is the one that is open, and hers was left.
        write("hers");
        open("luis2");
        write("his");
        rename("luis2", "ana");
        QTRY_COMPARE(entry_, "hers\nhis");
        QCOMPARE(chat_->chat(), "ana");
    }

    // The path a file was once kept at says little: caches get emptied.
    void aFileThatIsGoneIsOfferedAgain()
    {
        const QTemporaryDir cache;
        const QString path = cache.filePath("photo.png"), preview = cache.filePath("preview.png");
        QImage(8, 4, QImage::Format_RGB32).save(preview);
        const QJsonObject content{{"path", path}, {"thumbnail", preview}};
        store_ = {media("photo", "image", content), media("clip", "video", content)};
        open();
        // Its preview meanwhile, and its size from it.
        for (const char *id : {"photo", "clip"}) {
            QCOMPARE(view(id), "remote");
            QCOMPARE(shows(id, Conversation::ThumbnailRole).toString(), preview);
            QCOMPARE(shows(id, Conversation::WidthRole).toInt(), 8);
        }

        // The very same message comes back, now with its file.
        QImage(16, 16, QImage::Format_RGB32).save(path);
        QSignalSpy changes(chat_.get(), &Conversation::dataChanged);
        peer_->say(reported({store_[0], store_[1]}));
        QTRY_COMPARE(view("photo"), "here");
        QCOMPARE(shows("photo", Conversation::WidthRole).toInt(), 16);
        QTRY_COMPARE(view("clip"), "here");
        QVERIFY(changes.size() >= 2);
        // Once more, and nothing changes.
        changes.clear();
        peer_->say(reported({store_[0]}));
        QTest::qWait(30);
        QCOMPARE(changes.size(), 0);

        // The daemon deletes files of any chat, and says so once.
        QVERIFY(QFile::remove(path));
        QCOMPARE(view("photo"), "here");
        peer_->say({{"event", "media_removed"}, {"freed", 100}, {"files", 1}});
        QTRY_COMPARE(view("photo"), "remote");
        QCOMPARE(view("clip"), "remote");
        QCOMPARE(peer_->asked("fetch_media").size(), 0);
    }

    // The list must not jump when a picture comes.
    void aPictureHasItsPlaceBeforeItIsHere()
    {
        store_ = {media("photo", "image", {{"width", 1280}, {"height", 960}}), media("plain", "image")};
        open();
        QCOMPARE(shows("photo", Conversation::WidthRole).toInt(), 1280);
        QCOMPARE(shows("photo", Conversation::HeightRole).toInt(), 960);
        QCOMPARE(shows("plain", Conversation::WidthRole).toInt(), 0);
    }

    void aPictureThatCannotBeReadIsAFile()
    {
        const QTemporaryDir cache;
        const QString path = cache.filePath("photo.jpg");
        QFile file(path);
        QVERIFY(file.open(QIODevice::WriteOnly) && file.write("no picture") > 0);
        file.close();
        store_ = {media("photo", "image", {{"path", path}, {"width", 1280}, {"height", 960}})};
        open();
        QCOMPARE(shows("photo", Conversation::DrawableRole).toBool(), false);
        QSignalSpy viewer(chat_.get(), &Conversation::viewerWanted), files(chat_.get(), &Conversation::fileWanted);
        chat_->touch("photo");
        QCOMPARE(viewer.size(), 0);
        QCOMPARE(files.first(), (QVariantList{path, false}));
    }

    // The pages of the viewer are the pictures and videos, newest first.
    void theGalleryHoldsWhatCanBeSeen()
    {
        const QTemporaryDir cache;
        store_ = {message("words", 1000), media("photo", "image"), media("paper", "file"), media("clip", "video"), media("sticker", "sticker")};
        open();
        Gallery gallery(link_.get(), chat_.get());
        QCOMPARE(gallery.rowCount(), 0);
        QCOMPARE(gallery.open("paper"), -1);
        QCOMPARE(gallery.rowCount(), 0);
        QCOMPARE(gallery.open("photo"), 1);
        QCOMPARE(pages(gallery), QStringList({"clip", "photo"}));
        QCOMPARE(gallery.rowOf("paper"), -1);
        // How a download goes is seen there, too.
        peer_->say(transfer("photo", "running", 90, 200));
        QTRY_COMPARE(gallery.index(1).data(Conversation::PercentRole).toInt(), 45);
        QCOMPARE(gallery.index(1).data(Conversation::ViewRole).toString(), "downloading");
        peer_->say(transfer("photo", "done"));
        // One that arrives, and words that do not matter.
        QJsonObject fresh = media("new", "image");
        fresh["ts"] = 2000;
        peer_->say(reported({message("more", 1500), fresh}));
        QTRY_COMPARE(pages(gallery), QStringList({"new", "clip", "photo"}));
        // One that turns out to be no picture goes, unless it is on show.
        const QString path = keep(cache, "photo.jpg");
        peer_->say(reported({media("photo", "image", {{"path", path}})}));
        QTRY_COMPARE(gallery.index(2).data(Conversation::PathRole).toString(), path);
        QCOMPARE(pages(gallery), QStringList({"new", "clip", "photo"}));
        gallery.setShown("clip");
        gallery.setShown("new");
        QTRY_COMPARE(pages(gallery), QStringList({"new", "clip"}));
        gallery.close();
        QCOMPARE(gallery.rowCount(), 0);
    }

    // The user goes on looking at it, with what was said of it.
    void whatIsOnShowStaysWhenItsMessageGoes()
    {
        const QTemporaryDir cache;
        const QString path = keep(cache, "clip.webm");
        const auto clip = [&path](const char *id) { return media(id, "video", {{"path", path}, {"caption", id}}); };
        store_ = {clip("a"), clip("b"), clip("c"), clip("d"), media("e", "video")};
        open();
        Gallery gallery(link_.get(), chat_.get());
        const auto said = [&gallery](int row) { return gallery.index(row).data(gallery.roleNames().key("about")).toMap()["text"].toString(); };
        const QJsonObject removed{{"event", "message_removed"}, {"account", "a"}, {"chat", "ana"}, {"message", "c"}};
        QJsonObject revoked = message("b", 1000);
        revoked["content"] = QJsonObject{{"type", "deleted"}};
        for (const QJsonObject &event : {reported({revoked}), removed}) {
            const QString id = event == removed ? "c" : "b";
            QCOMPARE(gallery.open(id), id == "c" ? 2 : 3);
            const QStringList all = pages(gallery);
            peer_->say(event);
            QTRY_VERIFY(shows(id, Conversation::KindRole) != "video");
            QCOMPARE(pages(gallery), all);
            QCOMPARE(said(gallery.rowOf(id)), id);
            // It is beside the page the user turned to, and then out of sight.
            const int at = gallery.rowOf(id);
            gallery.setShown(all[at - 1]);
            QTest::qWait(30);
            QCOMPARE(pages(gallery), all);
            gallery.setShown(all[at - 2]);
            QTRY_COMPARE(gallery.rowOf(id), -1);
            QCOMPARE(gallery.rowCount(), all.size() - 1);
        }
        // Of one that is not here there is nothing to look at.
        QCOMPARE(gallery.open("e"), 0);
        revoked["id"] = "e";
        peer_->say(reported({revoked}));
        QTRY_COMPARE(pages(gallery), QStringList({"d", "a"}));
    }

    // What plays goes on when the daemon is back: its page is the same one.
    void theGalleryOutlivesANewConnection()
    {
        const QTemporaryDir cache;
        const QString path = keep(cache, "clip.webm");
        const auto clip = [&path](const char *id) { return media(id, "video", {{"path", path}}); };
        store_ = {clip("a"), clip("b"), clip("c")};
        open();
        Gallery gallery(link_.get(), chat_.get());
        QCOMPARE(gallery.open("b"), 1);
        QSignalSpy resets(&gallery, &Gallery::modelReset), gone(&gallery, &Gallery::rowsRemoved), reloaded(chat_.get(), &Conversation::reloaded);
        // Of the others one went, one came and one changed.
        store_ = {media("a", "video"), clip("b"), clip("d")};
        chat_->reload();
        QTRY_COMPARE(reloaded.size(), 1);
        QCOMPARE(pages(gallery), QStringList({"d", "b", "a"}));
        QCOMPARE(resets.size(), 0);
        QCOMPARE(gone.size(), 1);
        QCOMPARE(gone.first()[1].toInt(), 0);
        QCOMPARE(gallery.index(2).data(Conversation::ViewRole).toString(), "remote");
        // The one on show is not among those that were loaded.
        store_ = {clip("d")};
        chat_->reload();
        QTRY_COMPARE(reloaded.size(), 2);
        QCOMPARE(pages(gallery), QStringList({"d", "b"}));
        // Another conversation has nothing to do with it.
        gallery.close();
        open("bea");
        QCOMPARE(gallery.rowCount(), 0);
        QCOMPARE(gallery.open("d"), 0);
    }

    void aDownloadShowsHowItGoes()
    {
        store_ = {media("clip", "video", {{"size", 2'000'000}})};
        open();
        QCOMPARE(shows("clip", Conversation::NoteRole).toString(), media::sizeText(2'000'000));
        peer_->say(transfer("clip", "waiting"));
        QTRY_COMPARE(view("clip"), "waiting");
        QCOMPARE(shows("clip", Conversation::PercentRole).toInt(), -1);
        peer_->say(transfer("clip", "running", 90, 200));
        QTRY_COMPARE(view("clip"), "downloading");
        QCOMPARE(shows("clip", Conversation::PercentRole).toInt(), 45);
        QCOMPARE(shows("clip", Conversation::NoteRole).toString(), "45 %");
        // One of another chat is not this one.
        QJsonObject other = transfer("clip", "failed");
        QJsonObject body = other["transfer"].toObject();
        body["chat"] = "bea";
        other["transfer"] = body;
        peer_->say(other);
        QTest::qWait(30);
        QCOMPARE(view("clip"), "downloading");
        // It ends, and what the message says counts again.
        peer_->say(transfer("clip", "cancelled"));
        QTRY_COMPARE(view("clip"), "remote");
        QCOMPARE(toasts_, QStringList());
    }

    void aTapAsksForTheFileOrStopsIt()
    {
        store_ = {media("clip", "video"), media("gone", "image", {{"state", "gone"}}), media("bad", "file", {{"state", "failed"}})};
        open();
        QCOMPARE(view("gone"), "gone");
        QCOMPARE(view("bad"), "failed");
        instead_["fetch_media"] = {};
        chat_->touch("clip");
        // At once, before the daemon has said a word.
        QCOMPARE(view("clip"), "waiting");
        QTRY_COMPARE(peer_->asked("fetch_media").size(), 1);
        QCOMPARE(peer_->asked("fetch_media").first(), (QJsonObject{{"method", "fetch_media"}, {"account", "a"}, {"chat", "ana"}, {"message", "clip"}}));
        const qint64 asked = peer_->idOf("fetch_media");
        chat_->touch("clip");
        QTRY_COMPARE(peer_->asked("cancel_transfer").size(), 1);
        QCOMPARE(peer_->asked("cancel_transfer").first()["message"], "clip");
        QCOMPARE(peer_->asked("fetch_media").size(), 1);
        // The answer to the request that was stopped is nobody's news.
        peer_->reply(asked, error("Cancelled"));
        QTRY_COMPARE(view("clip"), "remote");
        QCOMPARE(toasts_, QStringList());

        // What failed or is gone can be asked for again.
        chat_->touch("gone");
        QTRY_COMPARE(peer_->asked("fetch_media").size(), 2);
        const qint64 gone = peer_->idOf("fetch_media");
        chat_->touch("bad");
        QTRY_COMPARE(peer_->asked("fetch_media").size(), 3);
        peer_->reply(peer_->idOf("fetch_media"), error("Not enough free space"));
        QTRY_COMPARE(toasts_, QStringList{text("Could not download") + ": " + goingOn(text("Not enough free space"))});
        QCOMPARE(view("bad"), "failed");
        QCOMPARE(view("gone"), "waiting");
        // The message says already that it is gone.
        peer_->reply(gone, error("The file is no longer on the server"));
        QTRY_COMPARE(view("gone"), "gone");
        QCOMPARE(toasts_.size(), 1);
    }

    // It gets no answer: nothing would ever end it.
    void aRequestEndsWithTheConnection()
    {
        store_ = {media("clip", "video")};
        open();
        instead_["fetch_media"] = {};
        chat_->touch("clip");
        QTRY_COMPARE(peer_->asked("fetch_media").size(), 1);
        peer_->leave();
        QTRY_COMPARE(view("clip"), "failed");
        chat_->reload();
    }

    void aVideoAndAFileOpenWhenTheyCome()
    {
        const QTemporaryDir cache;
        const auto here = [&cache](const QString &id, const QString &kind) {
            QFile file(cache.filePath(id));
            if (!file.open(QIODevice::WriteOnly) || file.write("x") != 1)
                qFatal("the test cannot write");
            return media(id, kind, {{"path", file.fileName()}});
        };
        store_ = {media("clip", "video"), media("paper", "file"), media("photo", "image")};
        open();
        QSignalSpy viewer(chat_.get(), &Conversation::viewerWanted), files(chat_.get(), &Conversation::fileWanted);
        instead_["fetch_media"] = {};
        chat_->touch("clip");
        peer_->say(reported({here("clip", "video")}));
        QTRY_COMPARE(viewer.size(), 1);
        QCOMPARE(viewer.first(), (QVariantList{"clip", true}));
        // Only once.
        peer_->say(reported({media("clip", "video"), here("clip", "video")}));
        // Of several, the one that was touched last; a picture stays where it is.
        chat_->touch("paper");
        chat_->touch("photo");
        peer_->say(reported({here("paper", "file"), here("photo", "image")}));
        QTRY_COMPARE(view("photo"), "here");
        QCOMPARE(viewer.size(), 1);
        QCOMPARE(files.size(), 0);
        // One that is here opens at once, and the daemon hears that it is used.
        QTRY_COMPARE(peer_->asked("fetch_media").size(), 3);
        peer_->forget();
        chat_->touch("paper");
        QCOMPARE(files.size(), 1);
        QCOMPARE(files.first().last().toBool(), false);
        QTRY_COMPARE(peer_->asked("fetch_media").size(), 1);
        QCOMPARE(peer_->asked("fetch_media").first()["message"], "paper");
    }

    // One without transfers only fetches; what it can do is all that is asked.
    void anOlderDaemonIsAskedForFilesOnly()
    {
        greetAs({});
        QVERIFY(!chat_->stoppable());
        store_ = {media("clip", "video"), media("photo", "image")};
        open();
        instead_["fetch_media"] = {};
        chat_->touch("clip");
        QCOMPARE(view("clip"), "waiting");
        // It cannot stop one, and does not hear of files in use.
        chat_->touch("clip");
        chat_->use("photo");
        QTest::qWait(30);
        QCOMPARE(peer_->asked("cancel_transfer").size(), 0);
        QCOMPARE(peer_->asked("list_transfers").size(), 0);
        QCOMPARE(peer_->asked("fetch_media").size(), 1);
        peer_->reply(peer_->idOf("fetch_media"), error("the server does not answer"));
        QTRY_COMPARE(view("clip"), "failed");
    }

    void whatIsSaidOfAVoiceMessage()
    {
        greetAs({"transfers", "played"});
        QJsonObject theirs = media("in", "voice", {{"duration_ms", 7000}, {"size", 18'000}, {"state", "remote"}});
        QJsonObject own = media("out", "voice", {{"duration_ms", 7000}, {"state", "remote"}}), song = media("song", "audio");
        own["outgoing"] = true;
        own["status"] = "failed";
        own["error"] = "Could not download";
        store_ = {theirs, own, song};
        open();
        QCOMPARE(shows("in", Conversation::CaptionRole), "0:07 · 18 kB");
        QCOMPARE(shows("in", Conversation::WhoRole), "Ana");
        QCOMPARE(shows("out", Conversation::WhoRole), text("You"));
        // Only what came in, and only voice messages.
        QCOMPARE(shows("in", Conversation::UnheardRole), true);
        QCOMPARE(shows("out", Conversation::UnheardRole), false);
        QCOMPARE(shows("song", Conversation::UnheardRole), false);
        theirs["played"] = own["played"] = true;
        peer_->say(reported({theirs, own}));
        QTRY_COMPARE(shows("in", Conversation::UnheardRole), false);
        QCOMPARE(shows("out", Conversation::PlayedRole), true);
        // Why a message was not sent.
        QCOMPARE(shows("out", Conversation::ProblemRole), text("Could not download"));
        QCOMPARE(shows("in", Conversation::ProblemRole), "");
        own["status"] = "sent";
        peer_->say(reported({own}));
        QTRY_COMPARE(shows("out", Conversation::ProblemRole), "");
        // Those to play after one, in their order.
        const QList<QJsonObject> after = chat_->since("out");
        QCOMPARE(after.size(), 2);
        QCOMPARE(after.first()["id"], "out");
        QCOMPARE(after.last()["id"], "song");
        QCOMPARE(chat_->since("nobody").size(), 0);
    }

    // From the bar of the player: one that is loaded, one of an older page,
    // and one that is nowhere near.
    void aMessageThatIsAskedForIsLookedFor()
    {
        fill(1200, [](int i) { return 1000 * i; });
        QSignalSpy reached(chat_.get(), &Conversation::reached);
        chat_->show(chat("ana"));
        // It waits for the first page.
        chat_->reach("m1190");
        QCOMPARE(reached.size(), 0);
        QTRY_COMPARE(reached.size(), 1);
        QCOMPARE(reached.last(), QVariantList({9, "m1190"}));
        QTRY_VERIFY(!chat_->loading());
        chat_->reach("m1199");
        QCOMPARE(reached.last(), QVariantList({0, "m1199"}));
        const int loaded = chat_->rowCount();
        chat_->reach(QStringLiteral("m%1").arg(1200 - loaded - 5));
        QTRY_COMPARE_WITH_TIMEOUT(reached.size(), 3, 10'000);
        QCOMPARE(reached.last().first().toInt(), loaded + 4);
        QCOMPARE(toasts_, QStringList());
        QTRY_VERIFY(!chat_->loading());
        QVERIFY(!chat_->hunting());
        const int before = chat_->rowCount();
        chat_->reach("nobody");
        QVERIFY(chat_->hunting());
        QTRY_COMPARE_WITH_TIMEOUT(toasts_, QStringList({text("That message is too far back to show here")}), 20'000);
        QCOMPARE(chat_->rowCount(), before + 20 * Paging::PAGE);
        QVERIFY(!chat_->hunting());
        // Leaving the chat gives it up.
        QTRY_VERIFY(!chat_->loading());
        chat_->reach("m0");
        chat_->close();
        open();
        QTest::qWait(400);
        QCOMPARE(reached.size(), 3);
    }

    // What was sent has one row, whatever comes first: the answer, the message
    // or its echo.
    void whatWasSentHasOneRow()
    {
        fill(3, [](int i) -> qint64 { return i * 1000; });
        open();
        QJsonObject own = message("local-1", 5000);
        own["outgoing"] = true;
        own["status"] = "pending";
        QJsonObject sent = own;
        sent["id"] = "$sent";
        sent["status"] = "sent";
        sent["replaces"] = "local-1";
        const QJsonObject removed{{"event", "message_removed"}, {"account", "a"}, {"chat", "ana"}, {"message", "local-1"}};
        QSignalSpy added(chat_.get(), &Conversation::rowsInserted), gone(chat_.get(), &Conversation::rowsRemoved);
        peer_->say(reported({own}));
        QTRY_COMPARE(shown(), QStringList({"m0", "m1", "m2", "local-1"}));
        chat_->replyTo("local-1");
        peer_->say(reported({sent}));
        QTRY_COMPARE(shown(), QStringList({"m0", "m1", "m2", "$sent"}));
        peer_->say(removed);
        peer_->say(reported({message("later", 9000)}));
        QTRY_COMPARE(shown().size(), 5);
        QCOMPARE(added.size(), 2);
        QCOMPARE(gone.size(), 0);
        // What is done with it meanwhile is done with the one it is now.
        QCOMPARE(chat_->reply()["id"], "$sent");
        chat_->react("local-1", "👍");
        QTRY_COMPARE(peer_->asked("react").size(), 1);
        QCOMPARE(peer_->asked("react").first()["message"], "$sent");
        QCOMPARE(chat_->menuOf("local-1")["message"], "$sent");
        // Later ones answer nothing by themselves.
        chat_->replyTo({});
        QJsonObject other = own;
        other["id"] = "local-0";
        peer_->say(reported({other}));
        other["id"] = "$other";
        other["replaces"] = "local-0";
        peer_->say(reported({other}));
        peer_->say(QJsonObject{{"event", "message_removed"}, {"account", "a"}, {"chat", "ana"}, {"message", "local-0"}});
        QTRY_VERIFY(shown().contains("$other"));
        chat_->sendText("on its own");
        QTRY_COMPARE(peer_->asked("send_text").size(), 1);
        QCOMPARE(peer_->asked("send_text").first()["reply_to"], QJsonValue());
        // The echo of the network came before anybody knew whose it is.
        QJsonObject second = own;
        second["id"] = "local-2";
        QJsonObject echo = sent;
        echo["id"] = "$second";
        echo.remove("replaces");
        QJsonObject told = echo;
        told["replaces"] = "local-2";
        QJsonObject removedToo = removed;
        removedToo["message"] = "local-2";
        peer_->say(reported({second}));
        peer_->say(reported({echo}));
        peer_->say(reported({told}));
        peer_->say(removedToo);
        QTRY_VERIFY(shown().contains("$second") && !shown().contains("local-2"));
        QCOMPARE(shown().count("$second"), 1);
    }

    // The network has it at another time than this device.
    void aRowWhoseTimeChangedMoves()
    {
        fill(4, [](int i) -> qint64 { return i * 1000; });
        open();
        QSignalSpy moved(chat_.get(), &Conversation::rowsMoved), gone(chat_.get(), &Conversation::rowsRemoved);
        QJsonObject own = message("local-1", 9000);
        own["outgoing"] = true;
        peer_->say(reported({own}));
        QTRY_COMPARE(shown().size(), 5);
        own["id"] = "$sent";
        own["replaces"] = "local-1";
        own["ts"] = 1500;
        peer_->say(reported({own}));
        QTRY_COMPARE(shown(), QStringList({"m0", "m1", "$sent", "m2", "m3"}));
        QCOMPARE(moved.size(), 1);
        QCOMPARE(gone.size(), 0);
        // The day is said by the message that starts it.
        const qint64 tomorrow = 86'400'000 * 3;
        store_[0]["ts"] = tomorrow;
        peer_->say(reported({store_[0]}));
        QTRY_COMPARE(shown(), QStringList({"m1", "$sent", "m2", "m3", "m0"}));
        QVERIFY(!shows("m0", Conversation::DayRole).toString().isEmpty());
        QVERIFY(!shows("m1", Conversation::DayRole).toString().isEmpty());
        QCOMPARE(shows("$sent", Conversation::DayRole).toString(), "");
    }

    void aWaitIsCountedDown()
    {
        open();
        QJsonObject own = message("local-1", 1000);
        own["outgoing"] = true;
        own["status"] = "pending";
        own["send"] = QJsonObject{{"phase", "waiting"}, {"code", "rate"}, {"at", QDateTime::currentMSecsSinceEpoch() + 1500}};
        peer_->say(reported({own}));
        QTRY_COMPARE(shows("local-1", Conversation::WaitRole).toString(), textWith("Sends in {}", "0:02"));
        QSignalSpy changed(chat_.get(), &Conversation::dataChanged);
        QTRY_VERIFY_WITH_TIMEOUT(!changed.isEmpty(), 3000);
        QCOMPARE(changed.first()[2].value<QList<int>>(), QList<int>({Conversation::WaitRole}));
        QTRY_COMPARE_WITH_TIMEOUT(shows("local-1", Conversation::WaitRole).toString(), textWith("Sends in {}", "0:00"), 3000);
        // Nothing is left to count.
        QTest::qWait(1100);
        changed.clear();
        QTest::qWait(1100);
        QCOMPARE(changed.size(), 0);
        own["send"] = QJsonObject{{"phase", "failed"}, {"code", "rejected"}, {"retry", true}};
        own["status"] = "failed";
        own["error"] = "the demo was asked to fail";
        peer_->say(reported({own}));
        QTRY_COMPARE(shows("local-1", Conversation::WaitRole).toString(), "");
        QCOMPARE(shows("local-1", Conversation::ProblemRole).toString(), daemonText("the demo was asked to fail"));
        QVERIFY(!shows("local-1", Conversation::RetryRole).toBool());
    }

    void aTextIsChangedInTheEntry()
    {
        const auto written = [this](const QString &text) { write(text); };
        connect(chat_.get(), &Conversation::rewritten, this, written);
        fill(3, [](int i) -> qint64 { return i * 1000; });
        open();
        write("half a thought");
        chat_->edit("m1");
        QVERIFY(chat_->editing());
        QCOMPARE(entry_, "m1");
        QCOMPARE(chat_->bar()["who"], text("Editing"));
        QCOMPARE(chat_->bar()["what"], "m1");
        // Nothing is sent for a text that is the same.
        chat_->sendText(" m1 ");
        QVERIFY(!chat_->editing());
        QCOMPARE(entry_, "half a thought");
        QCOMPARE(peer_->asked("edit_message").size() + peer_->asked("send_text").size(), 0);
        chat_->edit("m1");
        chat_->sendText("better");
        QCOMPARE(entry_, "half a thought");
        QTRY_COMPARE(peer_->asked("edit_message").size(), 1);
        const QJsonObject request = peer_->asked("edit_message").first();
        QCOMPARE(request["message"], "m1");
        QCOMPARE(request["body"], "better");
        // The user thinks better of it.
        chat_->edit("m1");
        write("what");
        chat_->leaveBar();
        QCOMPARE(entry_, "half a thought");
        // It is not taken: the new text is there again.
        instead_["edit_message"] = error("not now");
        chat_->edit("m1");
        chat_->sendText("better");
        QTRY_COMPARE(entry_, "better");
        QVERIFY(chat_->editing());
        QCOMPARE(toasts_, QStringList({text("Could not change the message")}));
        // It stays with its conversation, and what was being written too.
        open("other");
        QCOMPARE(entry_, "");
        QVERIFY(!chat_->editing());
        open();
        QVERIFY(chat_->editing());
        QCOMPARE(entry_, "better");
        chat_->leaveBar();
        QCOMPARE(entry_, "half a thought");
        // To reply is to leave it.
        chat_->edit("m1");
        chat_->replyTo("m2");
        QVERIFY(!chat_->editing());
        QCOMPARE(entry_, "half a thought");
        QCOMPARE(chat_->bar()["who"], textWith("Replying to {}", "Ana"));
    }

    void theLastOfTheUsersOwnIsTheOneThatGoingUpChanges()
    {
        const auto written = [this](const QString &text) { write(text); };
        connect(chat_.get(), &Conversation::rewritten, this, written);
        peer_->hello["features"] = QJsonArray{"transfers", "settings", "edit"};
        QSignalSpy greeted(link_.get(), &Link::greeted);
        peer_->drop();
        QVERIFY(greeted.wait());
        accounts_->replace({QJsonObject{{"id", "a"}, {"protocol", "telegram"}, {"state", QJsonObject{{"state", "online"}}}, {"features", QJsonObject{{"edit", true}}}}});
        fill(5, [](int i) -> qint64 { return i * 1000; });
        store_[1]["outgoing"] = true;
        store_[2]["outgoing"] = true;
        // A sticker has no text to change.
        store_[3] = media("m3", "sticker");
        store_[3]["ts"] = 3000;
        store_[3]["outgoing"] = true;
        open();
        chat_->editLast();
        QVERIFY(chat_->editing());
        QCOMPARE(entry_, "m2");
        chat_->leaveBar();
        // With none that can be, it does nothing.
        peer_->say({{"event", "message_removed"}, {"account", "a"}, {"chat", "ana"}, {"message", "m1"}});
        peer_->say({{"event", "message_removed"}, {"account", "a"}, {"chat", "ana"}, {"message", "m2"}});
        QTRY_COMPARE(chat_->rowCount(), 3);
        chat_->editLast();
        QVERIFY(!chat_->editing());
        QCOMPARE(entry_, "");
    }

    // Nothing the user wrote is lost when the message is gone.
    void aMessageIsDeletedWhileItIsChanged()
    {
        const auto written = [this](const QString &text) { write(text); };
        connect(chat_.get(), &Conversation::rewritten, this, written);
        const auto removed = [](const char *id) { return QJsonObject{{"event", "message_removed"}, {"account", "a"}, {"chat", "ana"}, {"message", id}}; };
        fill(3, [](int i) -> qint64 { return i * 1000; });
        open();
        write("half a thought");
        chat_->edit("m1");
        write("much better");
        peer_->say(removed("m1"));
        QTRY_VERIFY(!chat_->editing());
        QCOMPARE(entry_, "much better\nhalf a thought");
        write("");
        // While another conversation is on screen.
        chat_->edit("m2");
        write("changed there");
        open("other");
        peer_->say(removed("m2"));
        QTest::qWait(30);
        store_.clear();
        open();
        QTRY_COMPARE(entry_, "changed there");
        QVERIFY(!chat_->editing());
    }

    void anythingCanAnswerAMessage()
    {
        greetAs({"transfers", "resend"});
        fill(3, [](int i) -> qint64 { return i * 1000; });
        const auto account = [](bool takes) { return QJsonObject{{"id", "a"}, {"features", QJsonObject{{"reply_media", takes}}}}; };
        const QJsonObject voice{{"kind", "voice"}, {"path", "/v.ogg"}};
        open();
        for (const bool takes : {true, false}) {
            accounts_->replace({account(takes)});
            peer_->forget();
            const QJsonValue answered = takes ? QJsonValue("m1") : QJsonValue();
            chat_->replyTo("m1");
            chat_->sendSticker("s");
            QVERIFY(chat_->reply().isEmpty());
            QTRY_COMPARE(peer_->asked("send_sticker").size(), 1);
            const QJsonObject sticker = peer_->asked("send_sticker").first();
            QCOMPARE(sticker.contains("reply_to"), takes);
            QVERIFY(!takes || sticker["reply_to"] == answered);
            chat_->replyTo("m1");
            chat_->sendRecording("a", "ana", voice);
            QVERIFY(chat_->reply().isEmpty());
            QTRY_COMPARE(peer_->asked("send_media").size(), 1);
            QCOMPARE(peer_->asked("send_media").first().value("media").toObject().value("reply_to"), answered);
        }
        // It is still answered when that was not taken.
        instead_["send_sticker"] = error("no");
        chat_->replyTo("m2");
        chat_->sendSticker("s");
        QTRY_COMPARE(chat_->reply()["id"], "m2");
    }

    // Deleted for everyone it stays as a line, which nothing answers.
    void aMessageIsDeletedWhileItIsAnswered()
    {
        const auto deleted = [](const char *id) {
            QJsonObject out = message(id, 1000);
            out["content"] = QJsonObject{{"type", "deleted"}};
            return out;
        };
        fill(3, [](int i) -> qint64 { return i * 1000; });
        open();
        chat_->replyTo("m1");
        peer_->say(reported({deleted("m0")}));
        QTRY_COMPARE(shows("m0", Conversation::KindRole).toString(), "deleted");
        QCOMPARE(chat_->reply()["id"], "m1");
        QSignalSpy changed(chat_.get(), &Conversation::replyChanged);
        peer_->say(reported({deleted("m1")}));
        QTRY_VERIFY(chat_->reply().isEmpty());
        QCOMPARE(changed.size(), 1);
        QVERIFY(chat_->bar().isEmpty());
        // What was written stays, also while another conversation is on screen.
        write("half a thought");
        chat_->replyTo("m2");
        open("other");
        peer_->say(reported({deleted("m2")}));
        QTest::qWait(30);
        open();
        QVERIFY(chat_->reply().isEmpty());
        QCOMPARE(chat_->draft(), "half a thought");
    }

    void theOtherSideSeesARecording()
    {
        const auto told = [this] {
            QStringList out;
            for (const QJsonObject &one : peer_->asked("typing"))
                out.append(one["chat"].toString() + (one["active"].toBool() ? " on" : " off") + (one["voice"].toBool() ? " voice" : ""));
            return out;
        };
        accounts_->replace({QJsonObject{{"id", "a"}, {"features", QJsonObject{{"recording", true}}}}});
        open();
        // An older daemon would say that the user writes.
        chat_->recording(true);
        chat_->recording(false);
        greetAs({"recording"});
        chat_->recording(true);
        chat_->recording(true);
        // The recorder stops after the chat was left.
        open("other");
        chat_->recording(false);
        chat_->recording(false);
        QTRY_COMPARE(told(), QStringList({"ana on voice", "ana off voice"}));
        accounts_->replace({QJsonObject{{"id", "a"}, {"features", QJsonObject{{"recording", false}}}}});
        chat_->recording(true);
        chat_->recording(false);
        QTest::qWait(30);
        QCOMPARE(told().size(), 2);
        // And the user sees the one of the other side.
        peer_->say({{"event", "recording"}, {"account", "a"}, {"chat", "other"}, {"users", QJsonArray{"Ana"}}});
        QTRY_COMPARE(chat_->detail(), textWith("{} is recording a voice message…", "Ana"));
        peer_->say({{"event", "recording"}, {"account", "a"}, {"chat", "other"}, {"users", QJsonArray{}}});
        QTRY_COMPARE(chat_->detail(), "");
    }

    void whatIsAskedOfTheDaemonAboutAMessage()
    {
        QJsonObject liked = message("m", 1000);
        liked["reactions"] = QJsonArray{QJsonObject{{"emoji", "👍"}, {"count", 2}, {"mine", true}}, QJsonObject{{"emoji", "🎉"}, {"count", 1}, {"mine", false}}};
        store_ = {liked};
        open();
        // Given already it is taken back; one of somebody else is given.
        chat_->react("m", "👍");
        chat_->react("m", "🎉");
        QTRY_COMPARE(peer_->asked("react").size(), 2);
        QCOMPARE(peer_->asked("react").first()["emoji"], "");
        QCOMPARE(peer_->asked("react").last()["emoji"], "🎉");
        chat_->resend("m", true);
        chat_->remove("m", true);
        chat_->forward("a", "ana", "m", "b", "luis");
        chat_->setKeepMedia(true);
        QTRY_COMPARE(peer_->asked("set_chat_keep_media").size(), 1);
        QCOMPARE(peer_->asked("resend").first()["as_file"], true);
        QCOMPARE(peer_->asked("delete_message").first()["for_everyone"], true);
        const QJsonObject forward = peer_->asked("forward").first();
        QCOMPARE(forward["to_account"], "b");
        QCOMPARE(forward["to_chat"], "luis");
        QTRY_COMPARE(toasts_, QStringList({text("Sent")}));
        instead_["forward"] = error("not there");
        chat_->forward("a", "ana", "m", "b", "luis");
        QTRY_COMPARE(toasts_.last(), text("Could not forward the message"));
        // One that may pass can be asked for once more, and what a network does
        // not do cannot.
        instead_["react"] = error("the server does not answer");
        chat_->react("m", "🎉");
        QTRY_COMPARE(toasts_.last(), text("Could not react") + ": " + text("no connection"));
        const qsizetype reactions = peer_->asked("react").size();
        instead_["react"] = error("This chat does not allow that reaction");
        QVERIFY(again_);
        again_();
        QTRY_COMPARE(peer_->asked("react").size(), reactions + 1);
        QCOMPARE(peer_->asked("react").last()["emoji"], "🎉");
        QTRY_COMPARE(toasts_.last(), text("Could not react") + ": " + goingOn(daemonText("This chat does not allow that reaction")));
        QVERIFY(!again_);
        QSignalSpy dropped(chat_.get(), &Conversation::fileDropped);
        chat_->dropFile("m");
        QTRY_COMPARE(dropped.size(), 1);
        QCOMPARE(dropped.first().first(), "m");
    }

    // Once for every time that it is opened, where the network tells.
    void whoIsThereIsAskedOnce()
    {
        const auto account = [](const char *id, bool tells) {
            return QJsonObject{{"id", id}, {"protocol", "whatsapp"}, {"label", id}, {"state", QJsonObject{{"state", "online"}}}, {"features", QJsonObject{{"details", tells}}}};
        };
        greetAs({"settings", "identity", "details"});
        accounts_->replace({account("a", true), account("b", false)});
        instead_["chat_details"] = {{"reply", "chat_details"}, {"details", QJsonObject{{"account", "a"}, {"chat", "ana"}, {"online", true}}}};
        chat_->show(chat("ana"));
        // The network is there from the first moment on.
        QCOMPARE(chat_->detail(), "WhatsApp · a");
        const QString there = text("online") + " · WhatsApp · a";
        QTRY_COMPARE(chat_->detail(), there);
        QCOMPARE(chat_->detailTone(), "plain");
        peer_->say({{"event", "typing"}, {"account", "a"}, {"chat", "ana"}, {"users", QJsonArray{"Ana"}}});
        QTRY_COMPARE(chat_->detail(), text("typing…"));
        QCOMPARE(chat_->detailTone(), "lively");
        peer_->say({{"event", "typing"}, {"account", "a"}, {"chat", "ana"}, {"users", QJsonArray{}}});
        QTRY_COMPARE(chat_->detail(), there);
        QJsonObject down = account("a", true);
        down["state"] = QJsonObject{{"state", "offline"}};
        peer_->say({{"event", "account"}, {"account", down}});
        QTRY_COMPARE(chat_->detail(), text("Offline"));
        QCOMPARE(chat_->detailTone(), "trouble");
        peer_->say({{"event", "account"}, {"account", account("a", true)}});
        QTRY_COMPARE(chat_->detail(), there);
        chat_->reload();
        QTRY_VERIFY(!chat_->loading());
        QCOMPARE(peer_->asked("chat_details").size(), 1);

        // It is not that of the next one.
        QJsonObject other = chat("ana");
        other["account"] = "b";
        chat_->show(other);
        QCOMPARE(chat_->detail(), "WhatsApp · b");
        open("ana");
        QTRY_COMPARE(peer_->asked("chat_details").size(), 2);
        QTest::qWait(30);
        QCOMPARE(peer_->asked("chat_details").size(), 2);
    }

    // Who sent what in a group: a place among theirs, a face and a colour.
    void whatOthersSendInAGroupSaysWhoItIsFrom()
    {
        const auto from = [](const char *id, const char *sender, const char *name, qint64 time) {
            QJsonObject out = message(id, time);
            out["sender"] = sender;
            out["sender_name"] = name;
            return out;
        };
        const auto place = [this](const char *id) { return shows(id, Conversation::PlaceRole).toString(); };
        greetAs({"settings", "identity", "details"});
        accounts_->replace({QJsonObject{{"id", "a"}, {"protocol", "whatsapp"}, {"label", "a"}, {"state", QJsonObject{{"state", "online"}}}, {"features", QJsonObject{{"details", true}}}}});
        QTemporaryDir folder;
        const QString face = folder.filePath("face.png");
        instead_["chat_details"] = {{"reply", "chat_details"}, {"details", QJsonObject{{"account", "a"}, {"chat", "ana"}, {"members",
            QJsonArray{QJsonObject{{"id", "me"}, {"name", "Luis"}, {"me", true}}, QJsonObject{{"id", "@ana"}, {"name", "Ana"}, {"avatar", face}}, QJsonObject{{"id", "@luis"}, {"name", "Luis"}},
                QJsonObject{{"id", "@olga"}, {"name", "Olga"}}}}}}};
        QJsonObject answer = from("m4", "@luis", "Luis", 4000), own = from("m5", "me", "", 5000), lost = from("m6", "me", "", 6000);
        answer["reply_to"] = "m1";
        own["outgoing"] = true;
        own["reply_to"] = "m5";
        lost["outgoing"] = true;
        lost["reply_to"] = "gone";
        lost["reply"] = QJsonObject{{"sender_name", "Olga"}, {"text", "Hello"}};
        store_ = {from("m1", "@ana", "Ana", 1000), from("m2", "@ana", "Ana", 2000), from("m3", "@ana", "Ana", 3000), answer, own, lost};
        QJsonObject group = chat("ana");
        group["kind"] = "group";
        chat_->show(group);
        QVERIFY(chat_->faces());
        QTRY_COMPARE(chat_->rowCount(), 6);
        QCOMPARE(place("m1"), "first");
        QCOMPARE(place("m2"), "middle");
        QCOMPARE(place("m3"), "last");
        QCOMPARE(place("m4"), "single");
        QCOMPARE(place("m6"), "last");
        QTRY_COMPARE(shows("m3", Conversation::FaceRole).toString(), face);
        QCOMPARE(shows("m4", Conversation::FaceRole).toString(), "");
        QCOMPARE(shows("m5", Conversation::FaceRole).toString(), "");
        QCOMPARE(shows("m1", Conversation::SenderColorRole).toInt(), senders::colorOf("@ana"));
        QCOMPARE(shows("m5", Conversation::SenderColorRole).toInt(), -1);
        // A quote has that of who wrote what it quotes, also when only the
        // name is known; the user has none.
        QCOMPARE(shows("m4", Conversation::QuoteColorRole).toInt(), senders::colorOf("@ana"));
        QCOMPARE(shows("m5", Conversation::QuoteColorRole).toInt(), -1);
        QCOMPARE(shows("m6", Conversation::QuoteColorRole).toInt(), senders::colorOf("@olga"));
        QCOMPARE(shows("m1", Conversation::QuoteColorRole).toInt(), -1);

        // One that comes or goes changes the places of those beside it, and
        // they say so.
        QSignalSpy told(chat_.get(), &QAbstractItemModel::dataChanged);
        const auto toldPlaceOf = [&](const char *id) {
            return std::any_of(told.begin(), told.end(), [&](const QList<QVariant> &one) {
                const int first = one[0].toModelIndex().row(), last = one[1].toModelIndex().row();
                for (int row = first; row <= last; ++row)
                    if (one[2].value<QList<int>>().contains(Conversation::PlaceRole) && chat_->index(row).data(Conversation::IdRole).toString() == QLatin1String(id))
                        return true;
                return false;
            });
        };
        peer_->say(reported({from("m2b", "@luis", "Luis", 2500)}));
        QTRY_COMPARE(chat_->rowCount(), 7);
        QCOMPARE(place("m2"), "last");
        QCOMPARE(place("m3"), "single");
        QVERIFY(toldPlaceOf("m2") && toldPlaceOf("m3"));
        told.clear();
        peer_->say({{"event", "message_removed"}, {"account", "a"}, {"chat", "ana"}, {"message", "m2b"}});
        QTRY_COMPARE(chat_->rowCount(), 6);
        QCOMPARE(place("m2"), "middle");
        QCOMPARE(place("m3"), "last");
        QVERIFY(toldPlaceOf("m2") && toldPlaceOf("m3"));

        // In a channel all comes from the same one.
        group["kind"] = "channel";
        chat_->show(group);
        QVERIFY(!chat_->faces());
    }

    // The last of those that belong together tells what became of all of them. One
    // of the others only says so when it is something else, and it does as soon as
    // that is known.
    void oneThatWentAnotherWayThanTheLastSaysSo()
    {
        const auto own = [](const char *id, qint64 time, const char *status) {
            QJsonObject out = message(id, time);
            out["sender"] = "me";
            out["outgoing"] = true;
            out["status"] = status;
            return out;
        };
        const auto odd = [this] {
            QStringList out;
            for (int row = chat_->rowCount() - 1; row >= 0; --row)
                if (chat_->index(row).data(Conversation::OddRole).toBool())
                    out.append(chat_->index(row).data(Conversation::IdRole).toString());
            return out.join(' ');
        };
        store_ = {message("m0", 500), own("m1", 1000, "read"), own("m2", 2000, "read"), own("m3", 3000, "delivered"), message("m4", 4000)};
        open();
        QCOMPARE(odd(), "m1 m2");
        QSignalSpy told(chat_.get(), &QAbstractItemModel::dataChanged);
        const auto toldOf = [&](const char *id) {
            return std::any_of(told.begin(), told.end(), [&](const QList<QVariant> &one) {
                for (int row = one[0].toModelIndex().row(); row <= one[1].toModelIndex().row(); ++row)
                    if (one[2].value<QList<int>>().contains(Conversation::OddRole) && chat_->index(row).data(Conversation::IdRole).toString() == QLatin1String(id))
                        return true;
                return false;
            });
        };
        peer_->say(reported({own("m3", 3000, "read")}));
        QTRY_COMPARE(odd(), "");
        QVERIFY(toldOf("m1") && toldOf("m2"));
        // One that did not leave says so whatever became of the others.
        peer_->say(reported({own("m2", 2000, "failed")}));
        QTRY_COMPARE(odd(), "m2");
        peer_->say(reported({own("m3", 3000, "failed")}));
        QTRY_COMPARE(odd(), "m1 m2");
    }

    void theDayOfARowIsKnown()
    {
        fill(3, [](int i) -> qint64 { return i * 1000; });
        open();
        QCOMPARE(chat_->dayAt(-1), "");
        QCOMPARE(chat_->dayAt(chat_->rowCount()), "");
        // That of the line over the first one of it, also where that is not.
        const QString day = chat_->index(chat_->rowCount() - 1).data(Conversation::DayRole).toString();
        QVERIFY(!day.isEmpty() && chat_->index(0).data(Conversation::DayRole).toString().isEmpty());
        QCOMPARE(chat_->dayAt(0), day);
    }

    // The line over a day and what is told of it while the user scrolls say the
    // same, also once it is another one.
    void theDaysAreToldAnewWhenAnotherOneBegins()
    {
        const auto labels = [this] {
            QStringList out;
            for (int row = 0; row < chat_->rowCount(); ++row)
                if (const QString day = chat_->index(row).data(Conversation::DayRole).toString(); !day.isEmpty())
                    out.append(day);
            return out;
        };
        const QDateTime noon(QDate::currentDate(), QTime(12, 0));
        fill(3, [&](int i) -> qint64 { return noon.addDays(i - 2).toMSecsSinceEpoch(); });
        open();
        const QString weekday = labels().last();
        QCOMPARE(labels(), QStringList({text("Today"), text("Yesterday"), weekday}));
        QSignalSpy changed(chat_.get(), &Conversation::dataChanged);
        chat_->refreshDays();
        QCOMPARE(changed.size(), 0);
        const auto restore = qScopeGuard([before = Conversation::today] { Conversation::today = before; });
        Conversation::today = [] { return QDate::currentDate().addDays(1); };
        chat_->refreshDays();
        QCOMPARE(changed.size(), 1);
        QCOMPARE(changed[0][0].toModelIndex().row(), 0);
        QCOMPARE(changed[0][1].toModelIndex().row(), 2);
        QCOMPARE(changed[0][2].value<QList<int>>(), QList<int>{Conversation::DayRole});
        QCOMPARE(labels()[0], text("Yesterday"));
        for (int row = 0; row < 3; ++row)
            QCOMPARE(chat_->dayAt(row), labels()[row]);
        // A weekday is not kept for longer than a week.
        Conversation::today = [] { return QDate::currentDate().addDays(6); };
        chat_->refreshDays();
        QCOMPARE(changed.size(), 2);
        QVERIFY(labels()[2] != weekday);
        QCOMPARE(chat_->dayAt(2), labels()[2]);
    }

    // The words of an album stand where they belong, and a tap on one of its
    // reactions is about the part that has it.
    void theWordsAndReactionsOfAnAlbumBelongToItsParts()
    {
        const auto file = [](const char *id, int order, const char *caption) {
            QJsonObject out = part(id, order);
            out["content"] = QJsonObject{{"type", "media"}, {"kind", "file"}, {"name", id}, {"caption", caption}};
            return out;
        };
        QJsonObject second = file("f2", 1, "Two");
        second["reactions"] = QJsonArray{QJsonObject{{"emoji", "👍"}, {"count", 2}, {"mine", true}}};
        store_ = {file("f1", 0, "One"), second, file("f3", 2, "")};
        open();
        QCOMPARE(parts("f1", "beneath"), "One Two ");
        QCOMPARE(shows("f1", Conversation::BodyRole).toString(), "");
        const QVariantList reactions = shows("f1", Conversation::ReactionsRole).toList();
        QCOMPARE(reactions.size(), 1);
        QCOMPARE(reactions[0].toMap()["of"].toString(), "f2");
        QVERIFY(reactions[0].toMap()["mine"].toBool());
        // With one there is nothing to tell apart.
        peer_->say(reported({file("f2", 1, "")}));
        QTRY_COMPARE(shows("f1", Conversation::BodyRole).toString(), "One");
        QCOMPARE(parts("f1", "beneath").trimmed(), "");
    }

    void aReactionSaysWhatATapOnItIsAbout()
    {
        QJsonObject one = message("m1", 1000), sending = message("local-1", 2000);
        one["reactions"] = QJsonArray{QJsonObject{{"emoji", "👍"}, {"count", 1}, {"mine", false}}, QJsonObject{{"emoji", "emoji:7"}, {"count", 1}, {"mine", false}, {"picture", "/gone.png"}}};
        sending["outgoing"] = true;
        sending["status"] = "sending";
        sending["reactions"] = QJsonArray{QJsonObject{{"emoji", "👍"}, {"count", 1}, {"mine", false}}};
        store_ = {one, sending};
        open();
        const QVariantList given = shows("m1", Conversation::ReactionsRole).toList();
        QCOMPARE(given.size(), 2);
        QCOMPARE(given[0].toMap()["of"].toString(), "m1");
        // The file of a picture may not be there.
        QCOMPARE(given[1].toMap()["picture"].toString(), "");
        QCOMPARE(shows("local-1", Conversation::ReactionsRole).toList()[0].toMap()["of"].toString(), "");
    }

    void aLinkOnScreenIsAskedForOnceAndOnlyWhenWanted()
    {
        const auto text = [](const char *id, qint64 time, const char *body) {
            QJsonObject out = message(id, time);
            out["content"] = QJsonObject{{"type", "text"}, {"body", body}};
            return out;
        };
        const auto card = [this](const char *id) { return shows(id, Conversation::CardRole).toMap(); };
        store_ = {text("m1", 1000, "See https://a.example/?x=1."), text("m2", 2000, "Again https://a.example/?x=1 and https://b.example"), text("m3", 3000, "https://c.example"), text("m4", 4000, "Hello")};
        const QStringList all{"m1", "m2", "m3", "m4", "gone"};
        instead_["link_preview"] = {{"reply", "link_preview"}, {"preview", QJsonObject{{"url", "https://a.example/"}, {"site", "A"}, {"title", "Two\nlines"}, {"image", "/gone.png"}}}};
        // Not while the daemon cannot, nor while the user does not want it.
        open();
        chat_->wantPreviews(true);
        QVERIFY(!chat_->previews());
        chat_->seen(all);
        greetAs({"settings", "identity", "link_previews"});
        QTRY_COMPARE(chat_->rowCount(), 4);
        chat_->wantPreviews(false);
        QVERIFY(!chat_->previews());
        chat_->seen(all);
        QTest::qWait(30);
        QCOMPARE(peer_->asked("link_preview").size(), 0);

        QSignalSpy told(chat_.get(), &Conversation::previewsChanged);
        chat_->wantPreviews(true);
        QCOMPARE(told.size(), 1);
        QVERIFY(chat_->previews());
        // Only of what is on screen.
        chat_->seen({"m2", "m4"});
        QTRY_COMPARE(card("m1").value("title").toString(), "Two lines");
        QCOMPARE(card("m2").value("link").toString(), "https://a.example/?x=1");
        QCOMPARE(card("m2").value("picture").toString(), "");
        QVERIFY(card("m3").isEmpty() && card("m4").isEmpty());
        QCOMPARE(peer_->asked("link_preview").size(), 1);
        QCOMPARE(peer_->asked("link_preview").first()["url"].toString(), "https://a.example/?x=1");
        // One that tells nothing is not asked for again either.
        instead_["link_preview"] = {{"reply", "link_preview"}, {"preview", QJsonValue()}};
        chat_->seen(all);
        QTRY_COMPARE(peer_->asked("link_preview").size(), 2);
        chat_->seen(all);
        QTest::qWait(30);
        QCOMPARE(peer_->asked("link_preview").size(), 2);
        QVERIFY(card("m3").isEmpty());
        chat_->wantPreviews(false);
        QVERIFY(card("m1").isEmpty());
        chat_->wantPreviews(true);
        QVERIFY(!card("m1").isEmpty());
    }

    void callsAreOfferedInDirectChatsOnly()
    {
        const auto account = [](const char *id, bool calls) { return QJsonObject{{"id", id}, {"protocol", "whatsapp"}, {"calls", calls}}; };
        accounts_->replace({account("a", true), account("b", false)});
        const auto offers = [this](const char *account, const char *kind) {
            chat_->show({{"account", account}, {"id", "x"}, {"name", "x"}, {"kind", kind}});
            return chat_->calls();
        };
        QVERIFY(offers("a", "direct"));
        QVERIFY(!offers("a", "group"));
        QVERIFY(!offers("a", "channel"));
        QVERIFY(!offers("b", "direct"));
        QVERIFY(!offers("gone", "direct"));
        chat_->close();
        QVERIFY(!chat_->calls());
    }

    void aTextSentWithoutTheDaemonComesBackAtOnce()
    {
        open();
        peer_->leave();
        QTRY_VERIFY(!link_->up());
        chat_->sendText("hello");
        QCOMPARE(entry_, "hello");
        QCOMPARE(toasts_.last(), text("Could not send the message") + ": " + goingOn(text("Confluence is not running")));
        // Blank lines are not worth keeping; anything else is.
        write("\n ");
        chat_->sendText("again");
        QCOMPARE(entry_, "again");
        write("\nand more");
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

    // What moves in front of the user: a few that came at the end, once each.
    void aFewAtTheEndAreSeenToArrive()
    {
        fill(5, [](int i) { return 1000 * (i + 1); });
        QSignalSpy arrived(chat_.get(), &Conversation::arrived);
        const auto rows = [&arrived] { return arrived.isEmpty() ? QList<int>{-1} : arrived.takeFirst()[0].value<QList<int>>(); };
        open();
        // What was there before is.
        QCOMPARE(arrived.size(), 0);
        peer_->say(reported({message("n1", 9000)}));
        QTRY_COMPARE(shown().last(), "n1");
        QCOMPARE(rows(), QList<int>{0});
        peer_->say(reported({message("n2", 9100), message("n3", 9200), message("n4", 9300)}));
        QTRY_COMPARE(shown().last(), "n4");
        QCOMPARE(rows(), QList<int>({0, 1, 2}));
        // More of them do not, nor one that belongs further up, nor what changes.
        peer_->say(reported({message("o1", 9400), message("o2", 9500), message("o3", 9600), message("o4", 9700)}));
        QTRY_COMPARE(shown().last(), "o4");
        peer_->say(reported({message("between", 3500)}));
        QTRY_VERIFY(shown().contains("between"));
        peer_->say(reported({with(message("o4", 9700), "edited", true)}));
        QTRY_VERIFY(chat_->index(0).data(Conversation::EditedRole).toBool());
        QCOMPARE(arrived.size(), 0);
    }

    void oneThatWasSentArrivesOnce()
    {
        fill(3, [](int i) { return 1000 * (i + 1); });
        open();
        QSignalSpy arrived(chat_.get(), &Conversation::arrived), inserted(chat_.get(), &Conversation::rowsInserted), removed(chat_.get(), &Conversation::rowsRemoved);
        QJsonObject pending = with(with(message("local-1", 9000), "outgoing", true), "status", "pending");
        peer_->say(reported({pending}));
        QTRY_COMPARE(shown().last(), "local-1");
        QCOMPARE(arrived.size(), 1);
        QJsonObject sent = with(with(pending, "id", "real"), "status", "sent");
        sent["replaces"] = "local-1";
        peer_->say(reported({sent}));
        QTRY_COMPARE(shown().last(), "real");
        // The same row says it has left.
        QCOMPARE(arrived.size(), 1);
        QCOMPARE(inserted.size(), 1);
        QCOMPARE(removed.size(), 0);
        // Both at once are one, too.
        QJsonObject next = with(pending, "id", "local-2"), told = with(sent, "id", "other");
        told["replaces"] = "local-2";
        peer_->say(reported({next, told}));
        QTRY_COMPARE(shown().last(), "other");
        QCOMPARE(arrived.size(), 2);
        QCOMPARE(arrived.last()[0].value<QList<int>>(), QList<int>{0});
    }

    // A daemon from before `replaces` tells of it as of one that is gone and
    // another one.
    void soDoesOneOfAnOlderDaemon()
    {
        fill(3, [](int i) { return 1000 * (i + 1); });
        open();
        QSignalSpy arrived(chat_.get(), &Conversation::arrived), inserted(chat_.get(), &Conversation::rowsInserted), removed(chat_.get(), &Conversation::rowsRemoved);
        const auto pending = [](const char *id, qint64 time, const char *text) {
            return with(with(with(message(id, time), "outgoing", true), "status", "pending"), "content", QJsonObject{{"type", "text"}, {"body", text}});
        };
        const auto sent = [](const QJsonObject &was, const char *id) { return with(with(was, "id", id), "status", "sent"); };
        const auto gone = [](const char *id) { return QJsonObject{{"event", "message_removed"}, {"account", "a"}, {"chat", "ana"}, {"message", id}}; };
        // Two that say the same, and one that does not.
        const QJsonObject first = pending("local-1", 9000, "yes"), second = pending("local-2", 9100, "yes"), other = pending("local-3", 9200, "no");
        for (const QJsonObject &one : {first, second, other})
            peer_->say(reported({one}));
        QTRY_COMPARE(shown().last(), "local-3");
        QCOMPARE(arrived.size(), 3);
        inserted.clear();
        peer_->say(gone("local-1"));
        peer_->say(reported({sent(first, "real-1")}));
        QTRY_VERIFY(shown().contains("real-1"));
        QCOMPARE(shown().last(3), QStringList({"real-1", "local-2", "local-3"}));
        // In the other order as well.
        peer_->say(reported({sent(second, "real-2")}));
        peer_->say(gone("local-2"));
        QTRY_VERIFY(shown().contains("real-2"));
        // What another device sends meanwhile is another one.
        peer_->say(reported({with(pending("elsewhere", 9300, "maybe"), "status", "sent")}));
        QTRY_COMPARE(shown().last(4), QStringList({"real-1", "real-2", "local-3", "elsewhere"}));
        QCOMPARE(arrived.size(), 4);
        QCOMPARE(inserted.size(), 1);
        QCOMPARE(removed.size(), 0);
        // One that nothing came of goes, a little later; one that failed at once.
        QElapsedTimer since;
        since.start();
        peer_->say(gone("local-3"));
        QTRY_VERIFY(!shown().contains("local-3"));
        QVERIFY(since.elapsed() > 300);
        QCOMPARE(removed.size(), 1);
        peer_->say(reported({with(pending("local-4", 9400, "yes"), "status", "failed")}));
        QTRY_COMPARE(shown().last(), "local-4");
        peer_->say(reported({sent(pending("local-4", 9400, "yes"), "real-4")}));
        QTRY_COMPARE(shown().last(2), QStringList({"local-4", "real-4"}));
        since.start();
        peer_->say(gone("local-4"));
        QTRY_VERIFY(!shown().contains("local-4"));
        QVERIFY(since.elapsed() < 300);
        // One that says which it was needs nothing of that.
        greetAs({"transfers", "settings", "replaces"});
        QTRY_VERIFY(!chat_->loading());
        peer_->say(reported({pending("local-5", 9500, "yes")}));
        QTRY_COMPARE(shown().last(), "local-5");
        peer_->say(reported({with(pending("again", 9600, "yes"), "status", "sent")}));
        QTRY_COMPARE(shown().last(2), QStringList({"local-5", "again"}));
    }

    void theFirstOnesOfAChatAreItsHistory()
    {
        instead_["get_messages"] = {};
        QSignalSpy arrived(chat_.get(), &Conversation::arrived);
        chat_->show(chat("ana"));
        QTRY_COMPARE(peer_->asked("get_messages").size(), 1);
        // They were reported before the list came.
        peer_->say(reported({message("early", 9000)}));
        instead_.clear();
        peer_->reply(peer_->idOf("get_messages"), answer("get_messages", peer_->asked("get_messages").first()));
        QTRY_VERIFY(!chat_->loading());
        QTRY_COMPARE(shown(), QStringList{"early"});
        QCOMPARE(arrived.size(), 0);
        peer_->say(reported({message("late", 9100)}));
        QTRY_COMPARE(arrived.size(), 1);
    }

    void itSaysWhetherSomebodyWrites()
    {
        open();
        QVERIFY(!chat_->written());
        const auto writes = [this](const QJsonArray &who, const char *chat = "ana") { peer_->say({{"event", "typing"}, {"account", "a"}, {"chat", chat}, {"users", who}}); };
        writes({"Ana"});
        QTRY_VERIFY(chat_->written());
        writes({});
        QTRY_VERIFY(!chat_->written());
        // Of the chat on screen only.
        writes({"Eva"}, "other");
        writes({"Ana"});
        QTRY_VERIFY(chat_->written());
        open("third");
        QVERIFY(!chat_->written());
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
