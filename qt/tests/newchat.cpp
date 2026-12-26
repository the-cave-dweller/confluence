// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#include "NewChat.h"

#include "Fold.h"
#include "Stage.h"
#include "Tests.h"
#include "Texts.h"

#include <QSignalSpy>

// Beginning a conversation. The cases of the rules are those of the GTK
// interface, by the same names.
class NewChatTest : public QObject
{
    Q_OBJECT
    static QJsonObject contact(const char *id, const char *name, const char *detail = nullptr)
    {
        return {{"id", id}, {"name", name}, {"detail", detail ? QJsonValue(detail) : QJsonValue()}};
    }
    static QJsonObject account(const char *id, bool contacts = true, const char *protocol = "matrix", bool groups = true)
    {
        return {{"id", id}, {"protocol", protocol}, {"label", QString::fromLatin1(id) + "@example"}, {"features", QJsonObject{{"contacts", contacts}, {"new_group", groups}}}};
    }
    static QJsonObject told(const QJsonArray &contacts) { return {{"reply", "contacts"}, {"contacts", contacts}}; }
    static QStringList names(const People &people)
    {
        QStringList out;
        for (int row = 0; row < people.rowCount(); ++row)
            out.append(people.index(row).data(People::NameRole).toString());
        return out;
    }
    static QStringList chosen(const People &people)
    {
        QStringList out;
        for (int row = 0; row < people.rowCount(); ++row)
            if (people.index(row).data(People::ChosenRole).toBool())
                out.append(people.index(row).data(People::ContactRole).toString());
        return out;
    }

    std::unique_ptr<Stage> stage_;
    std::unique_ptr<NewChat> chat_;
    QStringList toasts_, begun_;
    void open(const QJsonArray &accounts)
    {
        stage_ = std::make_unique<Stage>(QStringList{"contacts"});
        chat_ = std::make_unique<NewChat>(&stage_->link, &stage_->accounts, &stage_->chats);
        toasts_.clear();
        begun_.clear();
        connect(chat_.get(), &NewChat::toast, this, [this](const QString &text) { toasts_.append(text); });
        connect(chat_.get(), &NewChat::begun, this, [this](const QString &account, const QString &chat) { begun_.append(account + '/' + chat); });
        stage_->accounts.replace(accounts);
        stage_->peer.answer = [](const QString &method, const QJsonObject &request) {
            if (method == "list_contacts") {
                if (request["query"].isNull())
                    return told({contact("e", "Élena", "+49 30 0113"), contact("b", "bruno", "bruno"), contact("a", "Ana")});
                return told({contact("a", "Ana"), contact("+1555", "+1 555", "+1 555")});
            }
            if (method == "start_chat" || method == "create_group")
                return QJsonObject{{"reply", "chat"}, {"chat", QJsonObject{{"account", request["account"]}, {"id", "new"}, {"name", "New"}, {"kind", "direct"}}}};
            return QJsonObject{{"reply", "ok"}};
        };
        chat_->open();
    }

private Q_SLOTS:
    void cleanup()
    {
        chat_.reset();
        stage_.reset();
    }

    void somebodyIsFoundByNameNumberOrAddress()
    {
        const QJsonObject elena = contact("e", "Élena Brandt", "+49 30 0113");
        for (const char *query : {"", "elena", "BRANDT", "0113", "+49 30"})
            QVERIFY2(contacts::matches(elena, search::wanted(query)), query);
        QVERIFY(!contacts::matches(elena, search::wanted("bruno")));
        QVERIFY(!contacts::matches(contact("x", "Bruno"), search::wanted("0113")));
    }

    void aNumberIsTheSameHoweverItIsWritten()
    {
        const QJsonObject elena = contact("e", "Élena Brandt", "+1 555 0113");
        for (const char *query : {"+15550113", "555-0113", "(555) 01.13", "15550", "1 555 01"})
            QVERIFY2(contacts::matches(elena, search::wanted(query)), query);
        for (const char *query : {"+15550114", "1 3", "+1 555 0113 x"})
            QVERIFY2(!contacts::matches(elena, search::wanted(query)), query);
        // The digits of an address are no number.
        QVERIFY(!contacts::matches(contact("m", "Marta", "@marta1:s2.org"), search::wanted("1-2")));
        QVERIFY(!contacts::matches(contact("m", "Marta", "@m123:s45.org"), search::wanted("234")));
    }

    void whomTheServiceFindsIsShownWhateverTheListSays()
    {
        const QJsonObject vera = contact("v", "Vera", "+1 555 0120");
        contacts::Look look;
        look.turnTo("@verita");
        QVERIFY(!look.shows(vera, true));
        look.found = {"v"};
        QVERIFY(look.shows(vera, true) && look.shows(vera, false));
        // For what was looked for then, and nothing else.
        look.turnTo("+1 555");
        QVERIFY(look.shows(vera, true) && !look.shows(vera, false));
        look.turnTo("bruno");
        QVERIFY(!look.shows(vera, true));
    }

    void enterChoosesOnlyWhomItWasMeantFor()
    {
        const auto look = [](const char *wanted, bool asking) {
            contacts::Look out;
            out.wanted = QString::fromLatin1(wanted);
            out.asking = asking;
            out.entered = true;
            return out;
        };
        // Somebody is there already.
        contacts::Look now = look("noor", true);
        QVERIFY(now.chooses(true) && !now.entered);
        // Once.
        QVERIFY(!now.chooses(true));

        // That one is still to come.
        contacts::Look later = look("+1 555 0199", true);
        QVERIFY(!later.chooses(false) && later.entered);
        later.asking = false;
        QVERIFY(later.chooses(true));
        // The whole list may have somebody when the query found nobody.
        contacts::Look listing = look("noor", false);
        listing.listing = true;
        QVERIFY(!listing.chooses(false) && listing.entered);
        // Nobody comes: whoever is shown afterwards was not meant.
        contacts::Look nobody = look("zzz", false);
        QVERIFY(!nobody.chooses(false) && !nobody.entered);

        // Something else is written by now.
        contacts::Look turned = look("noor", true);
        turned.turnTo("ana");
        QVERIFY(!turned.chooses(true));
        // With an empty field the first one is nobody in particular.
        QVERIFY(!look("", false).chooses(true));
    }

    void whatIsTypedAddsOnlyWhoIsNotThere()
    {
        const QList<QJsonObject> known{contact("a", "Ana"), contact("b", "Bruno")};
        QCOMPARE(contacts::beyond(known, {contact("b", "Bruno"), contact("+1 555", "+1 555")}), QList<QJsonObject>{contact("+1 555", "+1 555")});
        QCOMPARE(contacts::beyond({}, {}), QList<QJsonObject>());
    }

    void aGroupNeedsANameAndSomebodyInIt()
    {
        QVERIFY(contacts::canCreate("Hiking", 1) && contacts::canCreate("  Hiking ", 3));
        for (const auto &[name, members] : {std::pair("", 0), std::pair("Hiking", 0), std::pair("", 2), std::pair("   ", 2)})
            QVERIFY(!contacts::canCreate(name, members));
    }

    void onlyAccountsWithContactsBeginAConversation()
    {
        const QJsonArray accounts{account("a", false), account("b"), account("c")};
        const auto ids = [](const QList<QJsonObject> &accounts) {
            QStringList out;
            for (const QJsonObject &account : accounts)
                out.append(account["id"].toString());
            return out;
        };
        QCOMPARE(ids(contacts::able(accounts, {}, true)), QStringList({"b", "c"}));
        // An older daemon does not know any.
        QVERIFY(contacts::able(accounts, {}, false).isEmpty());
        QVERIFY(contacts::able({account("a", false)}, {}, true).isEmpty());
        // Nobody can be written to from one that is paused.
        const QJsonObject settings{{"accounts", QJsonObject{{"connect", QJsonObject{{"b", false}}}}}};
        QCOMPARE(ids(contacts::able(accounts, settings, true)), QStringList{"c"});
        QCOMPARE(contacts::accountText(account("b")), "Matrix · b@example");
    }

    void theContactsComeInTheirOrderAndAreSifted()
    {
        open({account("a")});
        People &people = *chat_->people();
        QVERIFY(people.busy());
        QTRY_COMPARE(names(people), QStringList({"Ana", "bruno", "Élena"}));
        QVERIFY(!people.busy());
        // A name is not said twice.
        QCOMPARE(people.index(1).data(People::DetailRole).toString(), "");
        QCOMPARE(people.index(2).data(People::DetailRole).toString(), "+49 30 0113");
        people.setQuery("elena");
        QCOMPARE(names(people), QStringList{"Élena"});
        QTRY_VERIFY(!people.busy());
        // An address that was typed is there for as long as it is written so.
        people.setQuery("+1 555");
        QVERIFY(people.busy());
        QTRY_COMPARE(people.first(), "+1555");
        QVERIFY(!people.busy());
        people.setQuery("");
        QCOMPARE(names(people), QStringList({"Ana", "bruno", "Élena"}));
        QCOMPARE(stage_->peer.asked("list_contacts").size(), 3);
    }

    void aLateAnswerIsDropped()
    {
        open({account("a")});
        People &people = *chat_->people();
        QTRY_VERIFY(!people.busy());
        stage_->peer.answer = [](const QString &, const QJsonObject &) { return QJsonObject(); };
        people.setQuery("+1");
        QTRY_COMPARE(stage_->peer.asked("list_contacts").size(), 2);
        const qint64 late = stage_->peer.idOf("list_contacts");
        people.setQuery("");
        QVERIFY(!people.busy());
        stage_->peer.reply(late, told({contact("+1", "+1")}));
        QTest::qWait(30);
        QCOMPARE(people.rowCount(), 3);
    }

    // Return can be faster than the daemon.
    void enterWaitsForWhoIsLookedFor()
    {
        open({account("a")});
        People &people = *chat_->people();
        QStringList picked;
        connect(&people, &People::picked, this, [&picked](const QString &contact) { picked.append(contact); });
        QTRY_VERIFY(!people.busy());
        people.enter();
        QVERIFY(picked.isEmpty());
        people.setQuery("ELE");
        people.enter();
        QCOMPARE(picked, QStringList{"e"});
        people.setQuery("+1 555");
        people.enter();
        QCOMPARE(picked.size(), 1);
        QTRY_COMPARE(picked, QStringList({"e", "+1555"}));
        // Something else that is written, or a tap, is what counts then.
        people.setQuery("+1 5");
        people.enter();
        people.setQuery("+1 55");
        QTRY_VERIFY(!people.busy());
        people.setQuery("+1 5");
        people.enter();
        people.turn("e");
        QTRY_VERIFY(!people.busy());
        QCOMPARE(picked.size(), 2);
    }

    // Why there is nobody stands where they would be.
    void contactsThatDoNotComeAreAskedForAgain()
    {
        open({account("a")});
        People &people = *chat_->people();
        const auto answer = stage_->peer.answer;
        stage_->peer.answer = [](const QString &, const QJsonObject &) { return QJsonObject{{"reply", "error"}, {"message", "no connection"}}; };
        QTRY_VERIFY(!people.busy());
        QCOMPARE(people.trouble(), text("Could not load the list") + ": " + text("no connection"));
        people.setQuery("ana");
        QCOMPARE(people.trouble(), "");
        QTRY_VERIFY(!people.busy());
        QCOMPARE(people.trouble(), text("Could not load the list") + ": " + text("no connection"));
        QCOMPARE(people.rowCount(), 0);
        QVERIFY(toasts_.isEmpty());
        // With the field empty the whole list is tried once more.
        stage_->peer.answer = answer;
        people.setQuery("");
        QVERIFY(people.busy());
        QTRY_COMPARE(people.rowCount(), 3);
        QCOMPARE(people.trouble(), "");
        people.setQuery("ana");
        QTRY_VERIFY(!people.busy());
        const qsizetype asked = stage_->peer.asked("list_contacts").size();
        people.setQuery("");
        QTest::qWait(30);
        QCOMPARE(stage_->peer.asked("list_contacts").size(), asked);
    }

    void aConversationBeginsOnce()
    {
        open({account("a"), account("b", false), account("c")});
        QCOMPARE(chat_->accounts().size(), 2);
        QCOMPARE(chat_->account(), "a");
        chat_->setAccount("c");
        chat_->begin("b");
        chat_->begin("e");
        QTRY_COMPARE(begun_, QStringList{"c/new"});
        const QList<QJsonObject> asked = stage_->peer.asked("start_chat");
        QCOMPARE(asked.size(), 1);
        QCOMPARE(asked.first(), QJsonObject({{"method", "start_chat"}, {"account", "c"}, {"contact", "b"}}));
        // It is in the list, whether its report came or not.
        QVERIFY(stage_->chats.contains({"c", "new"}));

        // One that fails is told, and the next can be tried.
        stage_->peer.answer = [](const QString &, const QJsonObject &) { return QJsonObject{{"reply", "error"}, {"message", "no connection"}}; };
        chat_->begin("b");
        QTRY_COMPARE(toasts_, QStringList{text("Could not open the chat") + ": " + text("no connection")});
        QCOMPARE(begun_.size(), 1);
        // Closed meanwhile, the user has gone somewhere else.
        stage_->peer.answer = [](const QString &, const QJsonObject &) { return QJsonObject(); };
        chat_->begin("e");
        QTRY_COMPARE(stage_->peer.asked("start_chat").size(), 3);
        chat_->close();
        stage_->peer.reply(stage_->peer.idOf("start_chat"), {{"reply", "chat"}, {"chat", QJsonObject{{"account", "c"}, {"id", "other"}}}});
        QTest::qWait(30);
        QCOMPARE(begun_.size(), 1);
    }

    void aGroupIsMadeOfThoseWithATick()
    {
        open({account("a")});
        QVERIFY(chat_->groups());
        chat_->openGroup();
        People &members = *chat_->members();
        QTRY_COMPARE(members.rowCount(), 3);
        QVERIFY(!chat_->complete());
        members.turn("e");
        members.turn("a");
        members.turn("b");
        members.turn("b");
        QCOMPARE(chosen(members), QStringList({"a", "e"}));
        // In the order they were chosen, also while they are not on the list.
        members.setQuery("nobody");
        QCOMPARE(members.members(), QStringList({"e", "a"}));
        QVERIFY(!chat_->complete());
        chat_->setName("  Hiking ");
        QVERIFY(chat_->complete());

        stage_->peer.answer = [](const QString &, const QJsonObject &) { return QJsonObject{{"reply", "error"}, {"message", "no connection"}}; };
        chat_->create();
        chat_->create();
        QTRY_COMPARE(chat_->property("problem").toString(), text("Could not create the group") + ": " + text("no connection"));
        const QList<QJsonObject> asked = stage_->peer.asked("create_group");
        QCOMPARE(asked.size(), 1);
        QCOMPARE(asked.first(), QJsonObject({{"method", "create_group"}, {"account", "a"}, {"name", "Hiking"}, {"members", QJsonArray{"e", "a"}}}));
        // Nothing is lost, and going back and forth neither loses it.
        chat_->openGroup();
        QCOMPARE(chat_->name(), "  Hiking ");
        QCOMPARE(members.members().size(), 2);
        stage_->peer.answer = [](const QString &, const QJsonObject &request) {
            return QJsonObject{{"reply", "chat"}, {"chat", QJsonObject{{"account", request["account"]}, {"id", "hiking"}, {"kind", "group"}}}};
        };
        chat_->create();
        QTRY_COMPARE(begun_, QStringList{"a/hiking"});
        // The next time it starts empty.
        chat_->people()->setQuery("elena");
        QCOMPARE(members.query(), "nobody");
        chat_->close();
        QCOMPARE(chat_->people()->query(), "");
        QCOMPARE(members.query(), "");
        chat_->open();
        chat_->openGroup();
        QCOMPARE(chat_->name(), "");
        QVERIFY(members.members().isEmpty());
    }

    // The members of a group are of one account, and so is what was looked for
    // among them.
    void aGroupStartsOverWithAnotherAccount()
    {
        open({account("a"), account("c")});
        chat_->openGroup();
        People &members = *chat_->members();
        QTRY_COMPARE(members.rowCount(), 3);
        members.setQuery("elena");
        members.turn("e");
        chat_->setName("Hiking");
        // Back and forth, with the same one.
        chat_->openGroup();
        QCOMPARE(members.query(), "elena");
        chat_->setAccount("c");
        chat_->openGroup();
        QCOMPARE(members.query(), "");
        QCOMPARE(chat_->name(), "");
        QVERIFY(members.members().isEmpty());
        QTRY_COMPARE(members.rowCount(), 3);
        QCOMPARE(stage_->peer.asked("list_contacts").last()["account"].toString(), "c");
    }

    // The sheet begins with an account of the tab.
    void theTabSaysWithWhichAccount()
    {
        open({account("a"), account("w", true, "whatsapp")});
        QCOMPARE(chat_->account(), "a");
        chat_->close();
        const auto chat = [](const char *account, const char *id) { return QJsonObject{{"account", account}, {"id", id}, {"name", id}, {"kind", "direct"}, {"last_ts", 1}}; };
        stage_->chats.replace({chat("a", "x"), chat("w", "y")});
        stage_->chats.setTab("whatsapp");
        chat_->open();
        QCOMPARE(chat_->account(), "w");
        // Without the daemon there is nobody.
        QVERIFY(chat_->able());
        stage_->peer.leave();
        QTRY_VERIFY(!chat_->able());
    }
};

CONFLUENCE_TEST(NewChatTest, "newchat")
#include "newchat.moc"
