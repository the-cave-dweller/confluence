// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#include "Accounts.h"
#include "Calls.h"
#include "ChatList.h"
#include "Conversation.h"
#include "Link.h"
#include "Peer.h"
#include "Settings.h"
#include "Shell.h"
#include "Tests.h"
#include "Texts.h"
#include "Transfers.h"

#include <QSignalSpy>

// The list of chats: what is chosen in it, by the user and by the program, and
// what it says while there is nothing to list.
class ChatsTest : public QObject
{
    Q_OBJECT
    struct Program {
        Link link;
        Settings settings{&link};
        Accounts accounts{&link};
        ChatList chats{&link, &accounts, &settings};
        Transfers transfers{&link};
        Conversation chat{&link, &accounts, &chats, &transfers};
        Calls calls{&link};
        Shell shell{&link, &accounts, &settings, &chats, &chat, &calls};
    };
    std::unique_ptr<Peer> peer_;
    std::unique_ptr<Program> p_;
    QJsonArray accounts_, chats_;
    QStringList waiting_;

    static QJsonObject account(const char *id, const char *protocol, const char *label = "")
    {
        return {{"id", id}, {"protocol", protocol}, {"label", label}, {"state", QJsonObject{{"state", "online"}}}};
    }
    static QJsonObject chat(const char *account, const char *id, int last, int unread = 0, const char *network = nullptr, const char *kind = "direct")
    {
        return {{"account", account}, {"id", id}, {"name", id}, {"kind", kind}, {"unread", unread}, {"last_ts", last}, {"network", network ? QJsonValue(network) : QJsonValue()}};
    }
    static QJsonObject remembered(const char *tab, bool unread = false, bool groups = false)
    {
        return {{"reply", "settings"}, {"settings", QJsonObject{{"interface", QJsonObject{{"tab", tab}, {"unread_only", unread}, {"groups_only", groups}}}}}, {"status", QJsonObject{}}};
    }
    QJsonObject answer(const QString &method, const QJsonObject &request)
    {
        if (waiting_.contains(method))
            return {};
        if (method == "list_accounts")
            return {{"reply", "accounts"}, {"accounts", accounts_}};
        if (method == "list_chats")
            return {{"reply", "chats"}, {"chats", chats_}};
        if (method == "list_calls")
            return {{"reply", "calls"}, {"calls", QJsonArray{}}};
        if (method == "get_messages" || method == "load_older")
            return {{"reply", "messages"}, {"messages", QJsonArray{}}, {"more", false}};
        if (method == "set_settings") {
            // Merged, as the daemon does.
            QJsonObject settings = peer_->settings["settings"].toObject(), group = settings["interface"].toObject();
            const QJsonObject changes = request["changes"]["interface"].toObject();
            for (auto it = changes.begin(); it != changes.end(); ++it)
                group[it.key()] = it.value();
            settings["interface"] = group;
            peer_->settings["settings"] = settings;
            return peer_->settings;
        }
        return {{"reply", "ok"}};
    }
    // What is on screen, from the top.
    QStringList shown() const
    {
        QStringList out;
        for (int row = 0; row < p_->chats.rowCount(); ++row)
            out.append(p_->chats.index(row).data(ChatList::ChatRole).toString());
        return out;
    }
    QStringList tabs() const { return ids("tabs"); }
    QStringList ids(const char *property) const
    {
        QStringList out;
        const QVariantList all = p_->chats.property(property).toList();
        for (const QVariant &one : all)
            out.append(one.toMap()["id"].toString());
        return out;
    }
    int count(const char *tab) const { return p_->chats.property("counts").toMap()[tab].toInt(); }
    QStringList roles(int role) const
    {
        QStringList out;
        for (int row = 0; row < p_->chats.rowCount(); ++row)
            out.append(p_->chats.index(row).data(role).toString());
        return out;
    }
    // What the settings were told, the last time.
    QJsonObject told() const
    {
        const QList<QJsonObject> asked = peer_->asked("set_settings");
        return asked.isEmpty() ? QJsonObject() : asked.last()["changes"]["interface"].toObject();
    }
    // Connects while a list has no answer, until the others are shown.
    void startWithout(const char *method)
    {
        Link::holdMs = 100;
        waiting_ = {method};
        QSignalSpy overdue(&p_->link, &Link::overdue);
        p_->link.start();
        QVERIFY(overdue.wait());
    }
    // The answer comes after all.
    void answerLate()
    {
        const QString method = waiting_.takeFirst();
        peer_->reply(peer_->idOf(method), answer(method, {}));
    }
    void start()
    {
        p_->link.start();
        QTRY_COMPARE(p_->chats.state(), "list");
    }
    // As the daemon tells that a chat has another id.
    void rename(const char *old, QJsonObject chat)
    {
        peer_->say({{"event", "chat_renamed"}, {"account", chat["account"]}, {"old", old}, {"chat", chat}});
        chat["replaces"] = old;
        peer_->say({{"event", "chat"}, {"chat", chat}});
        peer_->say({{"event", "chat_removed"}, {"account", chat["account"]}, {"chat", old}});
    }

private Q_SLOTS:
    void init()
    {
        waiting_.clear();
        accounts_ = {account("wa", "whatsapp", "+34 600"), account("mx", "matrix", "@me:beeper.com")};
        chats_ = {chat("wa", "ana", 90, 1), chat("wa", "team", 80, 0, nullptr, "group"), chat("mx", "rosa", 70, 2, "whatsapp"), chat("mx", "room", 60), chat("mx", "noor", 50, 3, "signal")};
        peer_ = std::make_unique<Peer>();
        peer_->settings = remembered("all");
        peer_->answer = [this](const QString &method, const QJsonObject &request) { return answer(method, request); };
        p_ = std::make_unique<Program>();
    }

    void cleanup()
    {
        p_.reset();
        peer_.reset();
        Link::awayMs = 5'000;
        ChatList::typingMs = 30'000;
        Link::holdMs = 15'000;
        ChatList::settingsMs = 1'000;
    }

    void theTabsAndWhatTheyCount()
    {
        start();
        QCOMPARE(tabs(), QStringList({"", "whatsapp", "matrix", "signal"}));
        QCOMPARE(count(""), 3);
        QCOMPARE(count("whatsapp"), 2);
        QCOMPARE(count("matrix"), 0);
        // Only what a chat changes is made anew.
        QSignalSpy other(&p_->chats, &ChatList::tabsChanged);
        peer_->say({{"event", "chat"}, {"chat", chat("mx", "room", 95, 1)}});
        QTRY_COMPARE(count("matrix"), 1);
        QCOMPARE(other.size(), 0);
        QCOMPARE(shown().first(), "room");
        // Its last chat goes while it is the one on screen.
        p_->chats.setTab("signal");
        QCOMPARE(shown(), QStringList{"noor"});
        peer_->say({{"event", "chat_removed"}, {"account", "mx"}, {"chat", "noor"}});
        QTRY_COMPARE(tabs(), QStringList({"", "whatsapp", "matrix"}));
        QCOMPARE(p_->chats.tab(), "");
        QCOMPARE(shown().size(), 4);
    }

    void aTabNarrowedDownToOneOfItsAccounts()
    {
        start();
        QVERIFY(p_->chats.marked());
        QCOMPARE(ids("sharing"), QStringList());
        QCOMPARE(roles(ChatList::ViaRole), QStringList({"", "", "", "", ""}));
        p_->chats.setTab("whatsapp");
        QCOMPARE(shown(), QStringList({"ana", "team", "rosa"}));
        QCOMPARE(ids("sharing"), QStringList({"", "wa", "mx"}));
        QCOMPARE(p_->chats.property("sharing").toList()[2].toMap()["name"].toString(), text("Beeper"));
        // Which one a chat comes through is not plain to see here.
        QVERIFY(p_->chats.marked());
        QCOMPARE(roles(ChatList::ViaRole), QStringList({"", "", textWith("via {}", text("Beeper"))}));
        QCOMPARE(roles(ChatList::NetworkRole), QStringList({"whatsapp", "whatsapp", "whatsapp"}));
        QCOMPARE(roles(ChatList::NetworkColorRole).last(), "#26a269");
        p_->chats.setAccount("mx");
        QCOMPARE(shown(), QStringList{"rosa"});
        // It is of that tab only, and is not remembered.
        p_->chats.setTab("matrix");
        QCOMPARE(p_->chats.account(), "");
        QCOMPARE(shown(), QStringList{"room"});
        QVERIFY(!p_->chats.marked());
        QTRY_COMPARE(peer_->asked("set_settings").size(), 2);
        QCOMPARE(told(), QJsonObject({{"tab", "matrix"}}));
    }

    void aSearchLooksInEveryTab()
    {
        chats_.append(QJsonObject{{"account", "wa"}, {"id", "anselm"}, {"name", "anselm"}, {"archived", true}});
        start();
        p_->chats.setTab("signal");
        p_->chats.setQuery("an");
        QCOMPARE(shown(), QStringList({"ana", "anselm"}));
        QVERIFY(p_->chats.marked());
        p_->chats.setQuery("");
        QCOMPARE(shown(), QStringList{"noor"});
        QVERIFY(!p_->chats.marked());
    }

    void aSearchFindsNamesFirstAndThenWhatWasSaid()
    {
        const auto said = [](QJsonObject chat, const char *name, const char *preview, bool pinned = false) {
            chat["name"] = name;
            chat["preview"] = preview;
            chat["pinned"] = pinned;
            return chat;
        };
        chats_ = {said(chat("wa", "ana", 90), "Ana", "¿Mañana?"), said(chat("wa", "team", 80, 0, nullptr, "group"), "Team", "Íñigo: 📷"),
            said(chat("mx", "nino", 10), "El Niño de Mañana", "Hello"), said(chat("mx", "old", 20), "Mañana es tarde", "Hello"), said(chat("mx", "noor", 5), "Noor", "manana", true)};
        start();
        QSignalSpy query(&p_->chats, &ChatList::queryChanged);
        p_->chats.setQuery(" MANANA");
        QVERIFY(p_->chats.searching());
        // Pinned ones first among those of a kind, then the latest.
        QCOMPARE(shown(), QStringList({"old", "nino", "noor", "ana"}));
        p_->chats.setQuery("inigo");
        QCOMPARE(shown(), QStringList{"team"});
        // The rest follows what is reported.
        peer_->say({{"event", "chat"}, {"chat", said(chat("wa", "ana", 95), "Ana", "Pregunta a Iñigo")}});
        QTRY_COMPARE(shown(), QStringList({"ana", "team"}));
        // Blanks look for nothing.
        p_->chats.setQuery("  ");
        QVERIFY(!p_->chats.searching());
        QCOMPARE(shown().size(), 5);
        QCOMPARE(query.size(), 3);
    }

    void theArchiveIsAPageOfTheList()
    {
        const auto archived = [](QJsonObject chat) {
            chat["archived"] = true;
            return chat;
        };
        chats_.append(archived(chat("wa", "flat", 40, 4, nullptr, "group")));
        chats_.append(archived(chat("mx", "tg", 30, 0, "telegram")));
        start();
        QCOMPARE(p_->chats.archived(), 2);
        QCOMPARE(p_->chats.archivedUnread(), 1);
        QVERIFY(!shown().contains("flat"));
        QSignalSpy chosen(&p_->chats, &ChatList::chosen);
        p_->chats.setArchive(true);
        QCOMPARE(shown(), QStringList({"flat", "tg"}));
        QCOMPARE(chosen.size(), 1);
        QVERIFY(p_->chats.marked());
        QCOMPARE(p_->chats.tabName(), "");
        // A search looks everywhere, and comes back to it.
        p_->chats.setQuery("ros");
        QCOMPARE(shown(), QStringList{"rosa"});
        p_->chats.setQuery("");
        QCOMPARE(shown(), QStringList({"flat", "tg"}));
        // Choosing a tab goes back to the list.
        p_->chats.setTab("whatsapp");
        QVERIFY(!p_->chats.archive());
        QCOMPARE(p_->chats.archived(), 1);
        QCOMPARE(p_->chats.tabName(), "WhatsApp");
        p_->chats.setArchive(true);
        p_->chats.setTab("whatsapp");
        QVERIFY(!p_->chats.archive());
        QCOMPARE(shown(), QStringList({"ana", "team", "rosa"}));
        // The toggles are for the list, and a chat opened from outside is in it.
        p_->chats.setUnreadOnly(true);
        p_->chats.setArchive(true);
        QCOMPARE(shown(), QStringList{"flat"});
        QCOMPARE(p_->chats.state(), "list");
        p_->shell.openChat("wa", "flat");
        QVERIFY(p_->chats.archive());
        p_->shell.openChat("mx", "noor");
        QVERIFY(!p_->chats.archive() && shown().contains("noor"));
        // The last one that leaves it takes it along.
        p_->chats.setTab("whatsapp");
        p_->chats.setArchive(true);
        peer_->say({{"event", "chat"}, {"chat", chat("wa", "flat", 40, 4, nullptr, "group")}});
        QTRY_VERIFY(!p_->chats.archive());
        QVERIFY(shown().contains("flat"));
        QCOMPARE(p_->chats.archived(), 0);
        p_->chats.setArchive(true);
        QVERIFY(!p_->chats.archive());
    }

    void aRowSaysWhatIsGoingOn()
    {
        QJsonObject team = chat("wa", "team", 80, 0, nullptr, "group");
        team["preview"] = "Carlos: 🏷";
        team["marked_unread"] = true;
        QJsonObject ana = chat("wa", "ana", 90);
        ana["preview"] = "See you";
        ana["last_outgoing"] = true;
        ana["last_status"] = "failed";
        chats_ = {ana, team};
        ChatList::typingMs = 100;
        start();
        const auto of = [this](int row, int role) { return p_->chats.index(row).data(role); };
        QCOMPARE(of(0, ChatList::DeliveryRole).toString(), "failed");
        QCOMPARE(of(1, ChatList::DeliveryRole).toString(), "");
        QCOMPARE(of(1, ChatList::SenderRole).toString(), "Carlos");
        QCOMPARE(of(1, ChatList::SignRole).toString(), "confluence-sticker-symbolic");
        QCOMPARE(of(1, ChatList::PreviewRole).toString(), text("Sticker"));
        QVERIFY(of(1, ChatList::FlaggedRole).toBool() && !of(0, ChatList::FlaggedRole).toBool());
        // Somebody writes, until that is told or for a while.
        const auto typing = [this](const QJsonArray &users) { peer_->say({{"event", "typing"}, {"account", "wa"}, {"chat", "team"}, {"users", users}}); };
        typing({"Carlos"});
        QTRY_VERIFY(of(1, ChatList::TypingRole).toBool());
        QVERIFY(!of(0, ChatList::TypingRole).toBool());
        typing({});
        QTRY_VERIFY(!of(1, ChatList::TypingRole).toBool());
        typing({"Carlos"});
        QTRY_VERIFY(of(1, ChatList::TypingRole).toBool());
        QTRY_VERIFY(!of(1, ChatList::TypingRole).toBool());
        ChatList::typingMs = 30'000;
        typing({"Carlos"});
        QTRY_VERIFY(of(1, ChatList::TypingRole).toBool());
        peer_->leave();
        QTRY_VERIFY(!of(1, ChatList::TypingRole).toBool());
    }

    void aToggleThatHidesEverythingSaysSo()
    {
        start();
        QSignalSpy chosen(&p_->chats, &ChatList::chosen);
        p_->chats.setTab("matrix");
        p_->chats.setUnreadOnly(true);
        QCOMPARE(chosen.size(), 2);
        QCOMPARE(shown(), QStringList());
        QCOMPARE(p_->chats.state(), "nothing");
        QCOMPARE(p_->chats.nothing(), textWith("No unread chats in {}", "Matrix"));
        QCOMPARE(p_->chats.icon(), "confluence-matrix-symbolic");
        // A search is about all of them.
        p_->chats.setQuery("xyz");
        QCOMPARE(p_->chats.state(), "list");
        p_->chats.setQuery("");
        p_->chats.showAll();
        QCOMPARE(p_->chats.state(), "list");
        QCOMPARE(p_->chats.tab(), "matrix");
        QCOMPARE(shown(), QStringList{"room"});
        // One that comes in shows by itself.
        p_->chats.setUnreadOnly(true);
        peer_->say({{"event", "chat"}, {"chat", chat("mx", "room", 95, 1)}});
        QTRY_COMPARE(p_->chats.state(), "list");
    }

    void aChatThatWasOpenedStaysWhenItIsRead()
    {
        start();
        p_->chats.setUnreadOnly(true);
        QCOMPARE(shown(), QStringList({"ana", "rosa", "noor"}));
        p_->shell.pickChat("wa", "ana");
        peer_->say({{"event", "chat"}, {"chat", chat("wa", "ana", 90, 0)}});
        QTRY_COMPARE(p_->chats.find({"wa", "ana"})["unread"].toInt(), 0);
        QCOMPARE(shown(), QStringList({"ana", "rosa", "noor"}));
        QVERIFY(p_->chats.unreadOnly());
        // Until another one is.
        p_->shell.pickChat("mx", "rosa");
        QCOMPARE(shown(), QStringList({"rosa", "noor"}));
        // Or the user chooses again.
        peer_->say({{"event", "chat"}, {"chat", chat("mx", "rosa", 70, 0, "whatsapp")}});
        QTRY_COMPARE(p_->chats.find({"mx", "rosa"})["unread"].toInt(), 0);
        p_->chats.setTab("whatsapp");
        QCOMPARE(shown(), QStringList());
    }

    void theChatBesideIsTheNextOfTheList()
    {
        start();
        const QStringList all = shown();
        QVERIFY(all.size() > 2);
        const auto beside = [this](bool forward) { return p_->chats.beside(p_->chat.account(), p_->chat.chat(), forward); };
        const auto next = [&beside] { return beside(true)["chat"].toString(); };
        const auto last = [&beside] { return beside(false)["chat"].toString(); };
        // With none open, or one that is not in the list, it is the first.
        QCOMPARE(next(), all.first());
        QCOMPARE(last(), all.first());
        const auto pick = [this](int row) { p_->shell.pickChat(p_->chats.index(row).data(ChatList::AccountRole).toString(), p_->chats.index(row).data(ChatList::ChatRole).toString()); };
        pick(1);
        QCOMPARE(next(), all[2]);
        QCOMPARE(last(), all[0]);
        QCOMPARE(beside(true)["row"].toInt(), 2);
        // It ends where the list does.
        pick(0);
        QVERIFY(beside(false).isEmpty());
        pick(int(all.size()) - 1);
        QVERIFY(beside(true).isEmpty());
        p_->chat.close();
        QCOMPARE(next(), all.first());
        p_->chats.setQuery("nobody is called this");
        QVERIFY(beside(true).isEmpty());
    }

    void aChatOpenedFromOutsideShowsInTheList()
    {
        start();
        p_->chats.setTab("signal");
        QTRY_COMPARE(peer_->asked("set_settings").size(), 1);
        peer_->say({{"event", "open_chat"}, {"account", "wa"}, {"chat", "team"}});
        QTRY_COMPARE(p_->chat.chat(), "team");
        QCOMPARE(p_->chats.tab(), "");
        QVERIFY(shown().contains("team"));
        // The program went there and not the user, so nothing is remembered,
        // until the user chooses something else.
        QTest::qWait(50);
        QCOMPARE(peer_->asked("set_settings").size(), 1);
        p_->chats.setGroupsOnly(true);
        QTRY_COMPARE(peer_->asked("set_settings").size(), 2);
        QCOMPARE(told(), QJsonObject({{"tab", "all"}, {"groups_only", true}}));
        // One that was found by searching leaves the tab as it was.
        p_->chats.showAll();
        p_->chats.setTab("signal");
        p_->chats.setQuery("ana");
        p_->shell.pickChat("wa", "ana");
        QCOMPARE(p_->chat.chat(), "ana");
        QCOMPARE(p_->chats.tab(), "signal");
    }

    void itComesBackAsItWasLeft()
    {
        peer_->settings = remembered("whatsapp", true);
        start();
        QCOMPARE(p_->chats.tab(), "whatsapp");
        QCOMPARE(shown(), QStringList({"ana", "rosa"}));
        // What the other interface does later does not move this one.
        peer_->say({{"event", "settings"}, {"settings", QJsonObject{{"interface", QJsonObject{{"tab", "signal"}}}}}, {"status", QJsonObject{}}});
        QTRY_COMPARE(p_->settings.value("interface.tab").toString(), "signal");
        QCOMPARE(p_->chats.tab(), "whatsapp");
        QCOMPARE(peer_->asked("set_settings").size(), 0);
        // But is what the next choice is compared with.
        p_->chats.setUnreadOnly(false);
        QTRY_COMPARE(peer_->asked("set_settings").size(), 1);
        QCOMPARE(told(), QJsonObject({{"tab", "whatsapp"}, {"unread_only", false}}));
    }

    void aRememberedTabThatIsNotThereIsTheOneWithEverything()
    {
        peer_->settings = remembered("telegram");
        start();
        QCOMPARE(p_->chats.tab(), "");
        QCOMPARE(shown().size(), 5);
        QTest::qWait(50);
        QCOMPARE(peer_->asked("set_settings").size(), 0);
    }

    void aChatOpenedAtTheStartIsInTheListThatComesBack()
    {
        peer_->settings = remembered("signal", true);
        p_->shell.openChat("wa", "team");
        start();
        QTRY_COMPARE(p_->chat.chat(), "team");
        QCOMPARE(p_->chats.tab(), "");
        QVERIFY(shown().contains("team"));
    }

    void nothingIsHiddenByATabThatIsNotKnownYet()
    {
        peer_->settings = remembered("signal");
        startWithout("list_accounts");
        // Nobody knows what network a chat is of.
        QCOMPARE(p_->chats.state(), "list");
        QCOMPARE(tabs(), QStringList());
        QCOMPARE(p_->chats.tab(), "");
        QCOMPARE(shown().size(), 5);
        answerLate();
        QTRY_COMPARE(p_->chats.tab(), "signal");
        QCOMPARE(shown(), QStringList{"noor"});
        QCOMPARE(peer_->asked("set_settings").size(), 0);
    }

    void norByAToggleThatIsNotThereYet()
    {
        peer_->settings = remembered("telegram", true);
        startWithout("list_chats");
        peer_->say({{"event", "chat"}, {"chat", chat("wa", "ana", 95)}});
        QTRY_COMPARE(shown(), QStringList{"ana"});
        QCOMPARE(p_->chats.state(), "list");
        QVERIFY(!p_->chats.toggles() && !p_->chats.unreadOnly());
        // That tab is not there, and the toggle is.
        answerLate();
        QTRY_COMPARE(shown(), QStringList({"rosa", "noor"}));
        QCOMPARE(p_->chats.tab(), "");
        QVERIFY(p_->chats.unreadOnly());
    }

    void whatIsOpenedOrChosenBeforeAllIsThereCounts()
    {
        peer_->settings = remembered("signal");
        startWithout("list_accounts");
        p_->shell.openChat("mx", "noor");
        QCOMPARE(p_->chat.chat(), "noor");
        QTest::qWait(20);
        QCOMPARE(shown().size(), 5);
        // It is in that tab, as it turns out.
        answerLate();
        QTRY_COMPARE(p_->chats.tab(), "signal");

        // And this one is not.
        p_ = std::make_unique<Program>();
        startWithout("list_accounts");
        p_->shell.openChat("wa", "ana");
        QTest::qWait(20);
        answerLate();
        QTRY_COMPARE(tabs().size(), 4);
        QCOMPARE(p_->chats.tab(), "");
        QVERIFY(shown().contains("ana"));

        // Nor does it leave what the user looks at.
        p_ = std::make_unique<Program>();
        startWithout("list_accounts");
        p_->chats.showAll();
        QTRY_COMPARE(peer_->asked("set_settings").size(), 1);
        QCOMPARE(told(), QJsonObject({{"tab", "all"}}));
        answerLate();
        QTRY_COMPARE(tabs().size(), 4);
        QCOMPARE(p_->chats.tab(), "");
    }

    void theListWaitsAMomentForTheSettings()
    {
        // The daemon looks for programs before it answers.
        const QJsonObject later = remembered("whatsapp");
        peer_->settings = {};
        ChatList::settingsMs = 200;
        p_->link.start();
        QTRY_COMPARE(p_->chats.rowCount(), 5);
        QCOMPARE(p_->chats.state(), "loading");
        // It does not take for ever.
        QTRY_COMPARE(p_->chats.state(), "list");
        QCOMPARE(p_->chats.tab(), "");
        peer_->reply(peer_->idOf("get_settings"), later);
        QTRY_COMPARE(p_->chats.tab(), "whatsapp");
    }

    void whatTheUserChoseMeanwhileCounts()
    {
        const QJsonObject later = remembered("whatsapp", true);
        peer_->settings = {};
        p_->link.start();
        QTRY_COMPARE(p_->chats.rowCount(), 5);
        p_->chats.setTab("signal");
        QCOMPARE(p_->chats.state(), "list");
        // Nobody knew what was kept.
        QTRY_COMPARE(told(), QJsonObject({{"tab", "signal"}, {"unread_only", false}, {"groups_only", false}}));
        peer_->reply(peer_->idOf("get_settings"), later);
        QTRY_VERIFY(p_->settings.known());
        QCOMPARE(p_->chats.tab(), "signal");
        QVERIFY(!p_->chats.unreadOnly());
    }

    void aDaemonWithoutSettingsIsNotWaitedFor()
    {
        peer_->hello["features"] = QJsonArray{"transfers"};
        ChatList::settingsMs = 60'000;
        start();
        p_->chats.setTab("signal");
        QTest::qWait(50);
        QCOMPARE(shown(), QStringList{"noor"});
        QCOMPARE(peer_->asked("set_settings").size(), 0);
    }

    void theListSaysWhatIsKnownSoFar()
    {
        QCOMPARE(p_->chats.state(), "loading");
        QVERIFY(p_->accounts.empty() && !p_->accounts.loaded());
        // Accounts may be told of before the chats are.
        waiting_ = {"list_chats"};
        chats_ = {};
        p_->link.start();
        QTRY_COMPARE(peer_->asked("list_chats").size(), 1);
        QTest::qWait(50);
        QCOMPARE(p_->chats.state(), "loading");
        peer_->reply(peer_->idOf("list_chats"), {{"reply", "chats"}, {"chats", QJsonArray{}}});
        QTRY_COMPARE(p_->chats.state(), "no-chats");
        peer_->say({{"event", "account_removed"}, {"account", "wa"}});
        peer_->say({{"event", "account_removed"}, {"account", "mx"}});
        QTRY_COMPARE(p_->chats.state(), "no-accounts");
        peer_->say({{"event", "account"}, {"account", account("wa", "whatsapp")}});
        peer_->say({{"event", "chat"}, {"chat", chat("wa", "ana", 1)}});
        QTRY_COMPARE(p_->chats.state(), "list");
    }

    void aDaemonThatIsNotThereIsLookedForAgain()
    {
        Link::awayMs = 300;
        peer_.reset();
        p_ = std::make_unique<Program>();
        QSignalSpy away(&p_->link, &Link::awayChanged);
        p_->link.start();
        QCOMPARE(p_->chats.state(), "loading");
        QVERIFY(away.wait());
        QCOMPARE(p_->chats.state(), "away");
        p_->shell.tryAgain();
        QCOMPARE(p_->chats.state(), "loading");
        QVERIFY(away.wait());
        QCOMPARE(p_->chats.state(), "away");
        peer_ = std::make_unique<Peer>();
        peer_->settings = remembered("all");
        peer_->answer = [this](const QString &method, const QJsonObject &request) { return answer(method, request); };
        p_->shell.tryAgain();
        QTRY_COMPARE(p_->chats.state(), "list");
        // What was told once stays while it is away.
        peer_->leave();
        QVERIFY(away.wait());
        QVERIFY(p_->link.away());
        QCOMPARE(p_->chats.state(), "list");
    }

    void aDaemonThatNeverStaysIsNotThere()
    {
        Link::awayMs = 1'500;
        const auto answers = peer_->answer;
        peer_->answer = [this](const QString &method, const QJsonObject &) {
            if (method == "list_chats")
                QTimer::singleShot(0, peer_.get(), [this] { peer_->drop(); });
            return QJsonObject();
        };
        QSignalSpy away(&p_->link, &Link::awayChanged);
        p_->link.start();
        QTRY_VERIFY(peer_->asked("hello").size() > 1);
        QCOMPARE(p_->chats.state(), "loading");
        QVERIFY(away.wait());
        QCOMPARE(p_->chats.state(), "away");
        // The user has it looked for, and it is no better.
        p_->shell.tryAgain();
        QCOMPARE(p_->chats.state(), "loading");
        QVERIFY(away.wait());
        QCOMPARE(p_->chats.state(), "away");
        peer_->answer = answers;
        QTRY_COMPARE(p_->chats.state(), "list");
        // One that was of use has its time again.
        away.clear();
        peer_->drop();
        QTRY_VERIFY(!p_->link.up());
        QTRY_VERIFY(p_->link.up());
        QCOMPARE(away.size(), 0);
    }

    void aDaemonThatTakesItsTimeIsThere()
    {
        Link::awayMs = 100;
        // It opens its store before it answers anything.
        const QJsonObject hello = std::exchange(peer_->hello, {});
        waiting_ = {"list_accounts", "list_chats", "list_calls"};
        p_->link.start();
        QTRY_COMPARE(peer_->asked("list_calls").size(), 1);
        QTest::qWait(300);
        QVERIFY(!p_->link.away());
        QCOMPARE(p_->chats.state(), "loading");
        peer_->reply(peer_->idOf("hello"), hello);
        while (!waiting_.isEmpty())
            answerLate();
        QTRY_COMPARE(p_->chats.state(), "list");
        // And the next one gets as long as any.
        QSignalSpy away(&p_->link, &Link::awayChanged);
        peer_->leave();
        QTRY_VERIFY(!p_->link.up());
        QVERIFY(!p_->link.away());
        QVERIFY(away.wait());
    }

    void theListsThatFailAreNotWaitedFor()
    {
        peer_->answer = [this](const QString &method, const QJsonObject &request) {
            return method.startsWith("list_") ? QJsonObject{{"reply", "error"}, {"message", "not today"}} : answer(method, request);
        };
        p_->link.start();
        QTRY_COMPARE(p_->chats.state(), "no-accounts");
    }

    void theHeaderIsAboutTheDaemonThatIsThere()
    {
        accounts_ = {account("wa", "whatsapp")};
        chats_ = {};
        QJsonObject offline = account("wa", "whatsapp");
        offline["state"] = QJsonObject{{"state", "offline"}};
        p_->link.start();
        QTRY_COMPARE(p_->chats.state(), "no-chats");
        QCOMPARE(p_->accounts.trouble(), "");
        peer_->say({{"event", "account"}, {"account", offline}});
        QTRY_COMPARE(p_->accounts.trouble(), text("Offline"));
        QCOMPARE(p_->accounts.troubled(), "");
        peer_->leave();
        QTRY_VERIFY(p_->accounts.unreachable());
        QCOMPARE(p_->accounts.trouble(), "");
    }

    void aRenamedChatIsThereOnce()
    {
        start();
        QCOMPARE(shown(), QStringList({"ana", "team", "rosa", "room", "noor"}));
        p_->shell.openChat("mx", "rosa");
        QTRY_VERIFY(!p_->chat.loading());
        peer_->say({{"event", "typing"}, {"account", "mx"}, {"chat", "rosa"}, {"users", QJsonArray{"Rosa"}}});
        QTRY_COMPARE(p_->chats.index(2).data(ChatList::TypingRole).toBool(), true);
        QSignalSpy came(&p_->chats, &ChatList::rowsInserted), went(&p_->chats, &ChatList::rowsRemoved), reset(&p_->chats, &ChatList::modelReset),
            removed(&p_->chats, &ChatList::removed), renamed(&p_->chats, &ChatList::renamed);
        rename("rosa", chat("mx", "tia", 70, 2, "whatsapp"));
        QTRY_COMPARE(renamed.size(), 1);
        QTRY_COMPARE(shown(), QStringList({"ana", "team", "tia", "room", "noor"}));
        QTest::qWait(ChatList::goneMs + 100);
        QCOMPARE(QList({came.size(), went.size(), reset.size(), removed.size(), renamed.size()}), QList<qsizetype>({0, 0, 0, 0, 1}));
        QCOMPARE(p_->chats.index(2).data(ChatList::TypingRole).toBool(), true);
        QCOMPARE(p_->chat.chat(), "tia");
        QVERIFY(p_->chats.contains({"mx", "rosa"}));
        QCOMPARE(p_->chats.find({"mx", "rosa"})["id"].toString(), "tia");
        // What asks for it by the old one is taken there.
        p_->shell.openChat("wa", "ana");
        p_->shell.openChat("mx", "rosa");
        QCOMPARE(p_->chat.chat(), "tia");
        // Of two that are one, the row that was there under the old id.
        rename("ana", chat("wa", "team", 95, 1));
        QTRY_COMPARE(shown(), QStringList({"team", "tia", "room", "noor"}));
        QCOMPARE(went.size(), 1);
        // One that is new has the old id: it is itself.
        peer_->say({{"event", "chat"}, {"chat", chat("mx", "rosa", 99)}});
        QTRY_COMPARE(shown(), QStringList({"rosa", "team", "tia", "room", "noor"}));
        QCOMPARE(p_->chats.calledNow({"mx", "rosa"}), ChatKey("mx", "rosa"));
    }

    // The list was made before that, or after it, and there was one already.
    void aChatRenamedWhileTheListsComeIsNotGone()
    {
        start();
        p_->shell.openChat("wa", "ana");
        QTRY_VERIFY(!p_->chat.loading());
        QSignalSpy closed(&p_->chat, &Conversation::closed);
        const auto again = [&](bool older, const char *old, const char *now) {
            peer_->leave();
            QTRY_VERIFY(!p_->link.up());
            waiting_ = {"list_chats"};
            peer_->forget();
            peer_->listen();
            QTRY_COMPARE(peer_->asked("list_chats").size(), 1);
            const QJsonArray before = chats_;
            chats_[0] = chat("wa", now, 90, 1);
            rename(old, chats_[0].toObject());
            waiting_.clear();
            peer_->reply(peer_->idOf("list_chats"), {{"reply", "chats"}, {"chats", older ? before : chats_}});
            QTRY_COMPARE(shown(), QStringList({now, "team", "rosa", "room", "noor"}));
            QTest::qWait(ChatList::goneMs + 100);
            QCOMPARE(shown(), QStringList({now, "team", "rosa", "room", "noor"}));
            QCOMPARE(p_->chat.chat(), now);
            QCOMPARE(closed.size(), 0);
        };
        again(true, "ana", "otto");
        again(false, "otto", "olaf");
    }

    // A search says where it found one by the id that it has.
    void aRenamedChatIsFoundUnderItsId()
    {
        start();
        p_->chats.setQuery("ros");
        QCOMPARE(shown(), QStringList{"rosa"});
        QJsonObject now = chat("mx", "tia", 70);
        now["name"] = "Rosa";
        rename("rosa", now);
        QTRY_COMPARE(shown(), QStringList{"tia"});
        p_->chats.setQuery("");
        QCOMPARE(shown(), QStringList({"ana", "team", "tia", "room", "noor"}));
    }

    // What the daemon keeps quiet about is the one on screen.
    void theFocusFollowsARenamedChat()
    {
        start();
        QQuickWindow window;
        p_->shell.setWindow(&window);
        window.show();
        window.requestActivate();
        QVERIFY(QTest::qWaitForWindowActive(&window));
        p_->shell.setChatShown(true);
        p_->shell.openChat("wa", "ana");
        const auto focus = [this] {
            const QList<QJsonObject> asked = peer_->asked("focus");
            return asked.isEmpty() ? QString() : asked.last()["chat"][1].toString();
        };
        QTRY_COMPARE(focus(), "ana");
        rename("ana", chat("wa", "otto", 90, 1));
        QTRY_COMPARE(focus(), "otto");
    }
};

CONFLUENCE_TEST(ChatsTest, "chats")
#include "chats.moc"
