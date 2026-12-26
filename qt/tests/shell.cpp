// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#include "Shell.h"

#include "Accounts.h"
#include "Calls.h"
#include "Conversation.h"
#include "Link.h"
#include "Peer.h"
#include "Settings.h"
#include "Tests.h"
#include "Texts.h"
#include "Transfers.h"

#include <QSignalSpy>

// What happens when the daemon is reached, goes away and comes back.
class ShellTest : public QObject
{
    Q_OBJECT
    struct Program {
        Link link;
        Accounts accounts{&link};
        ChatList chats{&link, &accounts};
        Transfers transfers{&link};
        Conversation chat{&link, &accounts, &chats, &transfers};
        Calls calls{&link};
        Settings settings{&link};
        Shell shell{&link, &accounts, &settings, &chats, &chat, &calls};
    };
    std::unique_ptr<Peer> peer_;
    std::unique_ptr<Program> p_;
    // Methods that are left without an answer.
    QStringList waiting_;
    QJsonArray accounts_, chats_, calls_, messages_;

    static QJsonObject account(const char *id, const char *state = "online") { return {{"id", id}, {"label", id}, {"protocol", "telegram"}, {"state", QJsonObject{{"state", state}}}}; }
    static QJsonObject chat(const char *id = "ana", int unread = 0, const char *account = "a")
    {
        return {{"account", account}, {"id", id}, {"name", id}, {"kind", "direct"}, {"unread", unread}, {"last_ts", 1000}};
    }
    static QJsonObject call(const char *state, const char *id = "c1") { return {{"id", id}, {"account", "a"}, {"chat", "ana"}, {"peer_name", "Ana"}, {"state", QJsonObject{{"state", state}}}}; }

    QJsonObject answer(const QString &method)
    {
        if (waiting_.contains(method))
            return {};
        if (method == "list_accounts")
            return {{"reply", "accounts"}, {"accounts", accounts_}};
        if (method == "list_chats")
            return {{"reply", "chats"}, {"chats", chats_}};
        if (method == "list_calls")
            return {{"reply", "calls"}, {"calls", calls_}};
        if (method == "get_messages" || method == "load_older")
            return {{"reply", "messages"}, {"messages", method == "load_older" ? QJsonArray{} : messages_}, {"more", false}};
        if (method == "link_preview")
            return {{"reply", "link_preview"}, {"preview", QJsonObject{{"url", "https://a.example"}, {"title", "A page"}}}};
        return {{"reply", "ok"}};
    }
    int unreadShown() const { return p_->chats.index(0).data(ChatList::UnreadRole).toInt(); }
    QString stateOfA() const
    {
        const QJsonObject account = p_->accounts.find("a");
        return account["state"]["state"].toString();
    }
    QStringList chatsShown() const
    {
        QStringList out;
        for (int row = 0; row < p_->chats.rowCount(); ++row)
            out.append(p_->chats.index(row).data(ChatList::ChatRole).toString());
        out.sort();
        return out;
    }
    // Connects while a list has no answer, and waits until it is overdue.
    void startWithout(const QStringList &methods)
    {
        Link::holdMs = 100;
        waiting_ = methods;
        QSignalSpy overdue(&p_->link, &Link::overdue);
        p_->link.start();
        QVERIFY(overdue.wait());
        for (const QString &method : methods)
            QCOMPARE(peer_->asked(method).size(), 1);
    }
    // The answer comes after all; what follows it is applied, too.
    void answerLate()
    {
        const QString method = waiting_.takeFirst();
        QSignalSpy events(&p_->link, &Link::event);
        peer_->reply(peer_->idOf(method), answer(method));
        peer_->say({{"event", "something_new"}});
        QTRY_COMPARE(events.size(), 1);
    }

private Q_SLOTS:
    void init()
    {
        waiting_.clear();
        accounts_ = {account("a")};
        chats_ = {chat()};
        calls_ = messages_ = {};
        peer_ = std::make_unique<Peer>();
        peer_->answer = [this](const QString &method, const QJsonObject &) { return answer(method); };
        p_ = std::make_unique<Program>();
    }

    void cleanup()
    {
        p_.reset();
        peer_.reset();
        Link::holdMs = 15'000;
    }

    void whatIsReportedMeanwhileIsNewerThanTheLists()
    {
        // The list says 0; the report that came before it says 5.
        waiting_ = {"list_chats"};
        p_->link.start();
        QTRY_COMPARE(peer_->asked("list_calls").size(), 1);
        QTRY_COMPARE(peer_->asked("list_chats").size(), 1);
        peer_->say({{"event", "chat"}, {"chat", chat("ana", 5)}});
        peer_->say({{"event", "call"}, {"call", call("ringing")}});
        QTest::qWait(50);
        QCOMPARE(p_->chats.rowCount(), 0);
        QVERIFY(!p_->calls.active());

        waiting_.clear();
        peer_->reply(peer_->idOf("list_chats"), answer("list_chats"));
        QTRY_COMPARE(p_->chats.rowCount(), 1);
        QCOMPARE(unreadShown(), 5);
        QVERIFY(p_->calls.ringing());
        QCOMPARE(p_->chats.index(0).data(ChatList::NetworkIconRole).toString(), "confluence-telegram-symbolic");
    }

    void aListThatFailsDoesNotKeepTheOthersBack()
    {
        waiting_ = {"list_calls"};
        p_->link.start();
        QTRY_COMPARE(peer_->asked("list_calls").size(), 1);
        peer_->reply(peer_->idOf("list_calls"), {{"reply", "error"}, {"message", "no calls today"}});
        QTRY_COMPARE(p_->chats.rowCount(), 1);
    }

    void aDaemonThatDoesNotAnswerDoesNotStopTheEvents()
    {
        Link::holdMs = 100;
        waiting_ = {"list_chats", "list_accounts", "list_calls"};
        p_->link.start();
        QTRY_COMPARE(peer_->asked("list_calls").size(), 1);
        peer_->say({{"event", "chat"}, {"chat", chat()}});
        QTRY_COMPARE(p_->chats.rowCount(), 1);
    }

    void theListsThatCameAreShownWithoutTheOneThatDoesNot()
    {
        p_->shell.openChat("a", "ana");
        startWithout({"list_calls"});
        QCOMPARE(chatsShown(), QStringList{"ana"});
        QCOMPARE(p_->accounts.raw().size(), 1);
        QVERIFY(p_->chat.isOpen());
        // And what is reported goes on.
        peer_->say({{"event", "chat"}, {"chat", chat("ana", 2)}});
        QTRY_COMPARE(unreadShown(), 2);

        calls_ = {call("active")};
        answerLate();
        QVERIFY(p_->calls.active());
        QCOMPARE(unreadShown(), 2);
    }

    // The other one may never come.
    void aListThatComesLateDoesNotWaitForAnother()
    {
        startWithout({"list_chats", "list_calls"});
        QCOMPARE(p_->accounts.raw().size(), 1);
        QCOMPARE(p_->chats.rowCount(), 0);
        answerLate();
        QCOMPARE(chatsShown(), QStringList{"ana"});
    }

    // The mark made by hand goes when the chat is opened, and not when the
    // window is come back to.
    void aChatThatWasMarkedIsReadOnOpeningIt()
    {
        QJsonObject marked = chat("bea");
        marked["marked_unread"] = true;
        chats_ = {chat("ana"), marked};
        p_->link.start();
        QTRY_COMPARE(p_->chats.rowCount(), 2);
        p_->shell.pickChat("a", "ana");
        p_->shell.setChatShown(true);
        QTest::qWait(30);
        QVERIFY(peer_->asked("mark_read").isEmpty());
        p_->shell.pickChat("a", "bea");
        QTRY_COMPARE(peer_->asked("mark_read").size(), 1);
        QCOMPARE(peer_->asked("mark_read").first()["chat"].toString(), "bea");
        // Marked while it is open, it stays so.
        p_->shell.setChatShown(false);
        p_->shell.setChatShown(true);
        QTest::qWait(30);
        QCOMPARE(peer_->asked("mark_read").size(), 1);
    }

    // The unread ones are counted before the daemon is told that they are read,
    // also when a phone comes back to the open one from the list.
    void whatIsNewIsMarkedBeforeItIsRead()
    {
        const auto message = [](int n) {
            const QString id = QStringLiteral("m%1").arg(n);
            return QJsonObject{{"account", "a"}, {"chat", "ana"}, {"id", id}, {"ts", 1000 * n}, {"content", QJsonObject{{"type", "text"}, {"body", id}}}};
        };
        const auto news = [this] {
            QStringList out;
            for (int row = 0; row < p_->chat.rowCount(); ++row)
                if (p_->chat.index(row).data(Conversation::NewsRole).toBool())
                    out.append(p_->chat.index(row).data(Conversation::IdRole).toString());
            return out;
        };
        chats_ = {chat("ana", 2)};
        messages_ = {message(1), message(2), message(3), message(4)};
        // Only what somebody looks at is read.
        QQuickWindow window;
        p_->shell.setWindow(&window);
        window.show();
        window.requestActivate();
        QTRY_VERIFY(window.isActive());
        p_->link.start();
        QTRY_COMPARE(p_->chats.rowCount(), 1);
        p_->shell.pickChat("a", "ana");
        p_->shell.setChatShown(true);
        QTRY_COMPARE(news(), QStringList{"m3"});
        QTRY_COMPARE(peer_->asked("mark_read").size(), 1);
        peer_->say({{"event", "chat"}, {"chat", chat("ana", 0)}});
        QTRY_COMPARE(unreadShown(), 0);
        QCOMPARE(news(), QStringList{"m3"});

        p_->shell.setChatShown(false);
        QVERIFY(news().isEmpty());
        peer_->say({{"event", "messages"}, {"account", "a"}, {"chat", "ana"}, {"messages", QJsonArray{message(5)}}});
        peer_->say({{"event", "chat"}, {"chat", chat("ana", 1)}});
        QTRY_COMPARE(unreadShown(), 1);
        p_->shell.setChatShown(true);
        QCOMPARE(news(), QStringList{"m5"});
        QTRY_COMPARE(peer_->asked("mark_read").size(), 2);
        // It knows the window, which goes now.
        p_.reset();
    }

    // A chat got another id while the lists were asked for: they have it by
    // that one, and what the daemon told of it is held back until they are in.
    void whatIsWrittenFollowsAChatWhoseNewIdCameWithTheLists()
    {
        chats_ = {chat("ana"), chat("bea")};
        p_->link.start();
        QTRY_COMPARE(p_->chats.rowCount(), 2);
        p_->shell.pickChat("a", "ana");
        p_->chat.setDraft("half a sentence");
        p_->shell.pickChat("a", "bea");

        waiting_ = {"list_chats"};
        peer_->forget();
        peer_->drop();
        QTRY_COMPARE(peer_->asked("list_chats").size(), 1);
        peer_->say({{"event", "chat_renamed"}, {"account", "a"}, {"old", "ana"}, {"chat", chat("ana-2")}});
        chats_ = {chat("ana-2"), chat("bea")};
        waiting_.clear();
        peer_->reply(peer_->idOf("list_chats"), answer("list_chats"));
        QTRY_COMPARE(chatsShown(), QStringList({"ana-2", "bea"}));
        QTest::qWait(ChatList::goneMs + 50);
        p_->shell.pickChat("a", "ana-2");
        QCOMPARE(p_->chat.draft(), "half a sentence");
    }

    // The daemon does not say which accounts there are: that is not to say that
    // there are none.
    void whatIsWrittenStaysWhenTheAccountsAreRefused()
    {
        chats_ = {chat("ana"), chat("bea")};
        const auto refuse = [this] {
            QTRY_COMPARE(peer_->asked("list_accounts").size(), 1);
            peer_->reply(peer_->idOf("list_accounts"), {{"reply", "error"}, {"message", "busy"}});
        };
        waiting_ = {"list_accounts"};
        p_->link.start();
        refuse();
        QTRY_COMPARE(p_->chats.rowCount(), 2);
        p_->shell.pickChat("a", "ana");
        p_->chat.setDraft("half a sentence");
        p_->shell.pickChat("a", "bea");
        peer_->forget();
        peer_->drop();
        refuse();
        QTest::qWait(ChatList::goneMs + 100);
        QCOMPARE(p_->chats.rowCount(), 2);
        p_->shell.pickChat("a", "ana");
        QCOMPARE(p_->chat.draft(), "half a sentence");
    }

    void aChatListThatComesLateIsOlderThanWhatWasReported()
    {
        chats_ = {chat("ana"), chat("bea"), chat("carl"), chat("dora", 0, "gone")};
        p_->shell.openChat("a", "carl");
        startWithout({"list_chats"});
        QVERIFY(!p_->chat.isOpen());
        peer_->say({{"event", "chat"}, {"chat", chat("ana", 5)}});
        peer_->say({{"event", "chat"}, {"chat", chat("new")}});
        peer_->say({{"event", "chat_removed"}, {"account", "a"}, {"chat", "bea"}});
        peer_->say({{"event", "account_removed"}, {"account", "gone"}});
        QTRY_COMPARE(p_->chats.rowCount(), 2);
        QTest::qWait(50);
        answerLate();
        QCOMPARE(chatsShown(), QStringList({"ana", "carl", "new"}));
        QCOMPARE(p_->chats.find({"a", "ana"})["unread"].toInt(), 5);
        // The one asked for at the start is there now.
        QCOMPARE(p_->chat.chat(), "carl");
    }

    void anAccountListThatComesLateIsOlderThanWhatWasReported()
    {
        accounts_ = {account("a", "connecting"), account("b"), account("c")};
        startWithout({"list_accounts"});
        peer_->say({{"event", "account"}, {"account", account("a", "online")}});
        peer_->say({{"event", "account"}, {"account", account("new")}});
        peer_->say({{"event", "account_removed"}, {"account", "b"}});
        QTRY_COMPARE(p_->accounts.raw().size(), 2);
        QTest::qWait(50);
        // The rows of the chats show the network of the account.
        QSignalSpy rows(&p_->chats, &ChatList::dataChanged);
        answerLate();
        QCOMPARE(rows.size(), 1);
        QCOMPARE(rows.first().last().value<QList<int>>(), QList<int>({ChatList::NetworkRole, ChatList::NetworkIconRole, ChatList::NetworkColorRole, ChatList::ViaRole}));
        QStringList ids;
        for (const QJsonValue &one : p_->accounts.raw())
            ids.append(one["id"].toString());
        QCOMPARE(ids, QStringList({"a", "c", "new"}));
        QCOMPARE(stateOfA(), "online");
    }

    void aCallListThatComesLateIsOlderThanWhatWasReported()
    {
        // It rang and ended meanwhile; another one began.
        calls_ = {call("ringing", "c1")};
        startWithout({"list_calls"});
        peer_->say({{"event", "call"}, {"call", call("ringing", "c1")}});
        peer_->say({{"event", "call"}, {"call", call("ended", "c1")}});
        peer_->say({{"event", "call"}, {"call", call("dialing", "c2")}});
        QTRY_VERIFY(p_->calls.active());
        QSignalSpy toasts(&p_->calls, &Calls::toast);
        answerLate();
        QVERIFY(p_->calls.active());
        QVERIFY(!p_->calls.ringing());
        QCOMPARE(toasts.size(), 0);
        // The first one would wait for the screen, and have it after this one.
        QTest::qWait(50);
        QCOMPARE(peer_->asked("call").size(), 0);
    }

    // Only what this connection reported is newer than its lists.
    void theListsOfTheNextConnectionCount()
    {
        p_->link.start();
        QTRY_COMPARE(p_->chats.rowCount(), 1);
        peer_->say({{"event", "chat"}, {"chat", chat("ana", 5)}});
        peer_->say({{"event", "account"}, {"account", account("a", "connecting")}});
        QTRY_COMPARE(unreadShown(), 5);
        QTRY_COMPARE(stateOfA(), "connecting");
        peer_->leave();
        QTRY_VERIFY(!p_->link.up());
        chats_ = {chat("ana", 1), chat("bea")};
        peer_->listen();
        QTRY_COMPARE_WITH_TIMEOUT(p_->chats.rowCount(), 2, 10'000);
        QCOMPARE(p_->chats.find({"a", "ana"})["unread"].toInt(), 1);
        QCOMPARE(stateOfA(), "online");
    }

    void aCallEndsWithTheDaemonAndTheConversationIsLoadedAgain()
    {
        calls_ = {call("active")};
        p_->link.start();
        QTRY_VERIFY(p_->calls.active());
        p_->shell.openChat("a", "ana");
        QTRY_VERIFY(!p_->chat.loading());
        QCOMPARE(p_->chat.rowCount(), 0);

        QSignalSpy opened(&p_->chat, &Conversation::opened), reloaded(&p_->chat, &Conversation::reloaded);
        peer_->leave();
        QTRY_VERIFY(!p_->link.up());
        QVERIFY(!p_->calls.active());

        calls_ = {};
        messages_ = {QJsonObject{{"account", "a"}, {"chat", "ana"}, {"id", "m"}, {"ts", 1}, {"content", QJsonObject{{"type", "text"}, {"body", "hello"}}}}};
        peer_->listen();
        QTRY_COMPARE_WITH_TIMEOUT(p_->chat.rowCount(), 1, 10'000);
        QCOMPARE(reloaded.size(), 1);
        QCOMPARE(opened.size(), 0);
        QVERIFY(!p_->calls.active());
    }

    void whatLinksLeadToStaysWhileTheDaemonIsAway()
    {
        const auto wanted = [](bool wanted) { return QJsonObject{{"reply", "settings"}, {"settings", QJsonObject{{"privacy", QJsonObject{{"link_previews", wanted}}}}}, {"status", QJsonObject{}}}; };
        const auto title = [this] { return p_->chat.index(0).data(Conversation::CardRole).toMap().value("title").toString(); };
        messages_ = {QJsonObject{{"account", "a"}, {"chat", "ana"}, {"id", "m"}, {"ts", 1}, {"content", QJsonObject{{"type", "text"}, {"body", "https://a.example"}}}}};
        peer_->hello["features"] = QJsonArray{"transfers", "settings", "link_previews"};
        peer_->settings = wanted(true);
        p_->link.start();
        p_->shell.openChat("a", "ana");
        QTRY_COMPARE(p_->chat.rowCount(), 1);
        QTRY_VERIFY(p_->chat.previews());
        p_->chat.seen({"m"});
        QTRY_COMPARE(title(), "A page");

        // Nobody turned them off: the settings are only out of reach.
        QSignalSpy told(&p_->chat, &Conversation::previewsChanged);
        peer_->leave();
        QTRY_VERIFY(!p_->link.up());
        QCOMPARE(title(), "A page");
        // There is nobody to ask about the others, and what shows them hears it.
        QVERIFY(!p_->chat.previews());
        QCOMPARE(told.size(), 1);

        peer_->listen();
        QTRY_VERIFY_WITH_TIMEOUT(p_->settings.known(), 10'000);
        QVERIFY(p_->chat.previews());
        QTRY_COMPARE(p_->chat.rowCount(), 1);
        QCOMPARE(title(), "A page");
        QCOMPARE(peer_->asked("link_preview").size(), 1);

        // With another interface they were, meanwhile.
        peer_->leave();
        QTRY_VERIFY(!p_->link.up());
        peer_->settings = wanted(false);
        peer_->listen();
        QTRY_VERIFY_WITH_TIMEOUT(p_->settings.known(), 10'000);
        QVERIFY(!p_->chat.previews());
        QCOMPARE(title(), "");
    }

    void aCallThatIsStillThereComesBack()
    {
        calls_ = {call("active")};
        p_->link.start();
        QTRY_VERIFY(p_->calls.active());
        peer_->leave();
        QTRY_VERIFY(!p_->calls.active());
        peer_->listen();
        QTRY_VERIFY_WITH_TIMEOUT(p_->calls.active(), 10'000);
    }

    void aCallTheDaemonNoLongerHasIsOver()
    {
        QSignalSpy toasts(&p_->calls, &Calls::toast);
        p_->calls.replace({call("active")});
        QVERIFY(p_->calls.active());
        p_->calls.replace({});
        QVERIFY(!p_->calls.active());
        QCOMPARE(toasts.size(), 1);
        QCOMPARE(toasts.first().first().toString(), text("Call ended"));
    }

    void aChatAskedForBeforeTheListOpensWithIt()
    {
        QSignalSpy wanted(&p_->shell, &Shell::chatWanted);
        p_->shell.openChat("a", "ana");
        QCOMPARE(wanted.size(), 0);
        p_->link.start();
        QTRY_COMPARE(wanted.size(), 1);
        QVERIFY(p_->chat.isOpen());
    }

    // It was made while the lists were on their way.
    void aChatAskedForThatWasOnlyReportedOpens()
    {
        chats_ = {};
        waiting_ = {"list_chats"};
        p_->shell.openChat("a", "ana");
        p_->link.start();
        QTRY_COMPARE(peer_->asked("list_chats").size(), 1);
        peer_->say({{"event", "chat"}, {"chat", chat()}});
        QTest::qWait(50);
        waiting_.clear();
        peer_->reply(peer_->idOf("list_chats"), answer("list_chats"));
        QTRY_COMPARE(p_->chat.chat(), "ana");
    }

    void theLastChatAskedForWins()
    {
        chats_ = {chat("ana"), chat("bea")};
        waiting_ = {"list_chats"};
        p_->shell.openChat("a", "ana");
        p_->link.start();
        QTRY_COMPARE(peer_->asked("list_chats").size(), 1);
        peer_->say({{"event", "open_chat"}, {"account", "a"}, {"chat", "bea"}});
        QTest::qWait(50);
        waiting_.clear();
        peer_->reply(peer_->idOf("list_chats"), answer("list_chats"));
        QTRY_VERIFY(p_->chat.isOpen());
        QCOMPARE(p_->chat.chat(), "bea");
    }

    // The daemon asks for the chat of who calls only to bring the window up.
    void theChatUnderACallThatRingsStaysTheOneItWas()
    {
        chats_ = {chat("ana"), chat("bea")};
        peer_->hello["features"] = QJsonArray{"settings", "switches"};
        p_->link.start();
        QTRY_COMPARE(p_->chats.rowCount(), 2);
        p_->shell.openChat("a", "bea");
        peer_->say({{"event", "call"}, {"call", call("ringing")}});
        QTRY_VERIFY(p_->calls.active());
        QVERIFY(p_->calls.staysFor("a", "ana"));
        QVERIFY(!p_->calls.staysFor("a", "bea"));
        QVERIFY(!p_->calls.staysFor("b", "ana"));
        QSignalSpy events(&p_->link, &Link::event);
        peer_->say({{"event", "open_chat"}, {"account", "a"}, {"chat", "ana"}});
        QTRY_COMPARE(events.size(), 1);
        QCOMPARE(p_->chat.chat(), "bea");
        // A notification does the same, and the user is free to go there.
        p_->shell.bringChat("a", "ana");
        QCOMPARE(p_->chat.chat(), "bea");
        p_->shell.openChat("a", "ana");
        QCOMPARE(p_->chat.chat(), "ana");
        // Of any other chat it is the usual thing, also during a call.
        peer_->say({{"event", "open_chat"}, {"account", "a"}, {"chat", "bea"}});
        QTRY_COMPARE(p_->chat.chat(), "bea");
        QVERIFY(p_->calls.shown());
        // Once it was answered its screen is left for the conversation.
        peer_->say({{"event", "call"}, {"call", call("active")}});
        QTRY_VERIFY(!p_->calls.ringing());
        peer_->say({{"event", "open_chat"}, {"account", "a"}, {"chat", "ana"}});
        QTRY_COMPARE(p_->chat.chat(), "ana");
        QVERIFY(!p_->calls.shown());
        QVERIFY(p_->calls.active());
        peer_->say({{"event", "call"}, {"call", call("ended")}});
        QTRY_VERIFY(!p_->calls.active());
        peer_->say({{"event", "open_chat"}, {"account", "a"}, {"chat", "ana"}});
        QTRY_COMPARE(p_->chat.chat(), "ana");
    }

    // Such a daemon has no other way to bring the window up for a call, and
    // asks for the chat once more when it was answered on its notification.
    void anOlderDaemonDoesNotTakeTheScreenOfACallAway()
    {
        chats_ = {chat("ana"), chat("bea")};
        p_->link.start();
        QTRY_COMPARE(p_->chats.rowCount(), 2);
        QVERIFY(!p_->link.has("switches"));
        p_->shell.openChat("a", "bea");
        QSignalSpy events(&p_->link, &Link::event);
        for (const char *state : {"ringing", "connecting", "active"}) {
            events.clear();
            peer_->say({{"event", "call"}, {"call", call(state)}});
            peer_->say({{"event", "open_chat"}, {"account", "a"}, {"chat", "ana"}});
            QTRY_COMPARE(events.size(), 2);
            QVERIFY(p_->calls.shown());
            QCOMPARE(p_->chat.chat(), "bea");
        }
        QCOMPARE(peer_->asked("call").size(), 0);
        // The user left it: there is nothing to bring up but the chat.
        p_->calls.leave();
        peer_->say({{"event", "open_chat"}, {"account", "a"}, {"chat", "ana"}});
        QTRY_COMPARE(p_->chat.chat(), "ana");
        QVERIFY(!p_->calls.shown());
        // That of another chat is what is asked for.
        p_->calls.comeBack();
        peer_->say({{"event", "open_chat"}, {"account", "a"}, {"chat", "bea"}});
        QTRY_COMPARE(p_->chat.chat(), "bea");
        QVERIFY(!p_->calls.shown());
        QVERIFY(p_->calls.active());
    }

    // The sound and the notification of a call are the daemon's; the window
    // comes up unless the user does not want to hear of calls.
    void aCallBringsTheWindowUpUnlessTheyAreOff()
    {
        QQuickWindow window;
        p_->shell.setWindow(&window);
        p_->link.start();
        QTRY_COMPARE(p_->chats.rowCount(), 1);
        peer_->say({{"event", "call"}, {"call", call("ringing")}});
        QTRY_VERIFY(window.isVisible());
        peer_->say({{"event", "call"}, {"call", call("ended")}});
        QTRY_VERIFY(!p_->calls.active());
        window.hide();

        int number = 1;
        const auto comesUp = [&](const QJsonObject &notifications) {
            peer_->say({{"event", "settings"}, {"settings", QJsonObject{{"notifications", notifications}}}, {"status", QJsonObject{}}});
            QJsonObject ringing = call("ringing");
            ringing["id"] = QStringLiteral("c%1").arg(++number);
            peer_->say({{"event", "call"}, {"call", ringing}});
            if (!QTest::qWaitFor([&] { return p_->calls.active(); }))
                return QStringLiteral("no call");
            QTest::qWait(30);
            const bool up = window.isVisible();
            ringing["state"] = QJsonObject{{"state", "ended"}};
            peer_->say({{"event", "call"}, {"call", ringing}});
            if (!QTest::qWaitFor([&] { return !p_->calls.active(); }))
                return QStringLiteral("it does not end");
            window.hide();
            return up ? QStringLiteral("up") : QStringLiteral("hidden");
        };
        QCOMPARE(comesUp({{"calls", false}}), "hidden");
        // An account that is silenced is so for its calls too.
        QCOMPARE(comesUp({{"calls", true}, {"accounts", QJsonObject{{"a", false}}}}), "hidden");
        QCOMPARE(comesUp({{"calls", true}, {"accounts", QJsonObject{{"b", false}}}}), "up");
        // The switch for messages has nothing to do with it.
        QCOMPARE(comesUp({{"calls", true}, {"enabled", false}, {"accounts", QJsonObject{{"a", true}}}}), "up");
        p_.reset();
    }

    // As the tray, a launcher or a script ask for them.
    void aPageOfTheSettingsHasAName()
    {
        QSignalSpy wanted(&p_->shell, &Shell::wanted);
        const auto asked = [&](const QString &name, const QString &parameter = {}) {
            wanted.clear();
            p_->shell.act(name, parameter);
            QStringList out;
            for (const QVariant &one : wanted.value(0))
                out.append(one.toString());
            return out;
        };
        QCOMPARE(asked("settings"), QStringList({"settings", ""}));
        QCOMPARE(asked("settings-page", "storage"), QStringList({"settings", "storage"}));
        QCOMPARE(asked("accounts"), QStringList({"settings", "accounts"}));
        QCOMPARE(asked("appearance"), QStringList({"settings", "appearance"}));
        // One that is not there leads to all of them.
        QCOMPARE(asked("settings-page", "kitchen"), QStringList({"settings", ""}));
        QCOMPARE(asked("stickers"), QStringList({"stickers", ""}));
        QCOMPARE(asked("nothing"), QStringList());
    }

    // It was hidden, as while something plays, or minimized.
    void whatFailedIsAskedForOnceMoreByItsNote()
    {
        QSignalSpy toasts(&p_->shell, &Shell::toast), offered(&p_->shell, &Shell::offered);
        int first = 0, second = 0;
        p_->shell.tell("no way", {});
        QCOMPARE(toasts.size(), 1);
        QCOMPARE(toasts.first().first().toString(), "no way");
        p_->shell.tell("one", [&first] { ++first; });
        p_->shell.tell("two", [&second] { ++second; });
        QCOMPARE(offered.size(), 2);
        // The note of the first is gone, and it is done once.
        p_->shell.again(offered.first().at(1).toInt());
        p_->shell.again(offered.last().at(1).toInt());
        p_->shell.again(offered.last().at(1).toInt());
        QCOMPARE(first, 0);
        QCOMPARE(second, 1);
        QCOMPARE(toasts.size(), 1);
    }

    void theWindowComesBackAsItWas()
    {
        QQuickWindow window;
        p_->shell.setWindow(&window);
        p_->shell.present();
        QCOMPARE(window.visibility(), QWindow::Windowed);
        window.showMaximized();
        window.hide();
        p_->shell.present();
        QCOMPARE(window.visibility(), QWindow::Maximized);
        window.setWindowStates(Qt::WindowMaximized | Qt::WindowMinimized);
        QCOMPARE(window.visibility(), QWindow::Minimized);
        p_->shell.present();
        QCOMPARE(window.visibility(), QWindow::Maximized);
        window.setWindowStates(Qt::WindowMaximized | Qt::WindowMinimized);
        window.hide();
        p_->shell.present();
        QCOMPARE(window.visibility(), QWindow::Maximized);
        window.showNormal();
        window.showMinimized();
        p_->shell.present();
        QCOMPARE(window.visibility(), QWindow::Windowed);
        // It knows the window, which goes now.
        p_.reset();
    }
};

CONFLUENCE_TEST(ShellTest, "shell")
#include "shell.moc"
