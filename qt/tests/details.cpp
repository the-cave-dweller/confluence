// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#include "Details.h"

#include "Adding.h"
#include "ChatMenu.h"
#include "Fold.h"
#include "Stage.h"
#include "Tests.h"
#include "Texts.h"

using enum details::Section;
using members::Act;

// The page about a chat, and what is done with a group from there. The cases of
// what is on it are those of the GTK interface, by the same names.
class DetailsTest : public QObject
{
    Q_OBJECT
    using Sections = QList<details::Section>;
    using Acts = QList<Act>;

    static inline const QStringList FEATURES{"details", "search", "mute", "storage", "caps", "chat_actions", "chats", "contacts"};
    static inline const QJsonArray RUNS{"admin.name", "admin.description", "admin.add", "admin.remove", "admin.roles", "chat.leave"};

    static QJsonObject account(const QJsonObject &features = {}) { return {{"id", "a"}, {"protocol", "whatsapp"}, {"label", "a@example"}, {"features", features}}; }
    static QJsonObject chat(const char *kind, const QJsonArray &caps)
    {
        return {{"account", "a"}, {"id", "c"}, {"name", "Family"}, {"kind", kind}, {"caps", caps}, {"membership", "member"}};
    }
    // What the daemon says of a chat it knows nothing else of.
    static QJsonObject bare(QJsonObject more = {})
    {
        more["account"] = "a";
        more["chat"] = "c";
        return more;
    }
    static QJsonObject member(const char *role, const QString &id = QStringLiteral("ana"), const QString &name = QStringLiteral("Ana"))
    {
        return {{"id", id}, {"name", name}, {"role", role}, {"admin", QLatin1String(role) == QLatin1String("admin")}, {"me", false}, {"detail", QJsonValue()}};
    }
    static QJsonObject with(QJsonObject one, const char *key, const QJsonValue &value)
    {
        one[QLatin1String(key)] = value;
        return one;
    }
    static QStringList without(QStringList features, const QStringList &gone)
    {
        features.removeIf([&gone](const QString &name) { return gone.contains(name); });
        return features;
    }
    static details::Has having(const QStringList &features)
    {
        return [features](const QString &name) { return features.contains(name); };
    }
    static Sections of(const QJsonObject &chat, const QJsonObject &known, const QStringList &features = FEATURES)
    {
        return details::sections(account(), chat, known, having(features));
    }
    static Acts acts(const QJsonArray &caps, const QJsonObject &one, const QStringList &features = {"caps", "contacts"})
    {
        return members::acts(account({{"contacts", true}}), chat("group", caps), one, having(features));
    }
    static QStringList idsOf(const QAbstractItemModel &model, int role = MemberList::MemberRole)
    {
        QStringList out;
        for (int row = 0; row < model.rowCount(); ++row)
            out.append(model.index(row, 0).data(role).toString());
        return out;
    }

    // The page over a daemon that has the group, and answers what a test says.
    struct Page {
        Stage stage{FEATURES};
        ChatActs acts{&stage.link, &stage.accounts, &stage.chats};
        ChatDetails info{&stage.link, &stage.accounts, &stage.chats, &stage.chat, &acts};
        Adding adding{&stage.link, &stage.chat};
        QStringList toasts;
        // What the daemon knows, and what it says to `administer`.
        QJsonObject known = bare({{"topic", "Dinners"}, {"member_count", 3}, {"members", QJsonArray{member("owner", "me", "Demo"), member("admin"), member("member", "ben", "Ben")}}});
        QJsonObject answer{{"reply", "admin"}, {"result", QJsonObject{}}};
        QJsonArray contacts;

        Page()
        {
            stage.peer.answer = [this](const QString &method, const QJsonObject &request) {
                if (method == "chat_details")
                    return known.isEmpty() ? QJsonObject{{"reply", "error"}, {"message", "Not now"}} : QJsonObject{{"reply", "chat_details"}, {"details", known}};
                if (method == "administer")
                    return answer;
                if (method == "list_contacts")
                    return QJsonObject{{"reply", "contacts"}, {"contacts", contacts}};
                if (method == "start_chat")
                    return QJsonObject{{"reply", "chat"}, {"chat", with(chat("direct", {}), "id", request["contact"])}};
                return QJsonObject{{"reply", "messages"}, {"messages", QJsonArray()}, {"more", false}};
            };
            QObject::connect(&info, &ChatDetails::toast, &info, [this](const QString &text) { toasts.append(text); });
            QObject::connect(&adding, &Adding::toast, &info, [this](const QString &text) { toasts.append(text); });
            stage.peer.say({{"event", "account"}, {"account", with(account({{"details", true}, {"contacts", true}, {"delete_chat", true}}), "caps", QJsonArray())}});
            say(chat("group", RUNS));
            [&] { QTRY_VERIFY(!stage.accounts.empty() && stage.chats.contains({"a", "c"})); }();
        }
        void say(const QJsonObject &chat) { stage.peer.say({{"event", "chat"}, {"chat", chat}}); }
        void show(const QString &id = QStringLiteral("c"))
        {
            stage.chat.show(stage.chats.find({"a", id}));
            info.open();
            QTRY_VERIFY(!stage.chat.loading() && !stage.chat.details().isEmpty());
        }
        // What was asked to be done with the group.
        QList<QJsonObject> asked()
        {
            QList<QJsonObject> out;
            const QList<QJsonObject> all = stage.peer.asked("administer");
            for (const QJsonObject &one : all)
                out.append(one["action"].toObject());
            return out;
        }
        qsizetype inquiries() { return stage.peer.asked("chat_details").size(); }
        void answers(const QJsonObject &result) { answer["result"] = result; }
    };

private Q_SLOTS:
    void thePageOfAPersonSaysWhoItIs()
    {
        const QJsonObject ana = chat("direct", {"chat.clear"});
        const QJsonObject person = bare({{"topic", "At work"}, {"address", "+1 555 0100"}, {"online", true}});
        QCOMPARE(of(ana, person), Sections({Address, About, Presence, Media, Mute, Keep, Search, Danger}));
        // What nobody tells is not there.
        QCOMPARE(of(ana, {}), Sections({Media, Mute, Keep, Search, Danger}));
        QCOMPARE(of(ana, bare()), Sections({Media, Mute, Keep, Search, Danger}));
        QCOMPARE(of(ana, bare({{"topic", " "}, {"address", ""}, {"last_seen", 1}})), Sections({Presence, Media, Mute, Keep, Search, Danger}));
        // Nobody runs a chat of two, whatever the caps say.
        QCOMPARE(of(chat("direct", {"admin.add", "admin.description"}), bare()), Sections({Media, Mute, Keep, Search, Danger}));
    }

    void thePageOfAGroupSaysWhoIsInIt()
    {
        const QJsonObject club = chat("group", {"chat.leave"}), group = bare({{"topic", "Dinners"}, {"member_count", 4}, {"members", QJsonArray{member("member")}}});
        QCOMPARE(of(club, group), Sections({Topic, Media, Mute, Keep, Search, Members, Danger}));
        // They come a moment later.
        QCOMPARE(of(club, {}), Sections({Media, Mute, Keep, Search, Danger}));
        QCOMPARE(of(club, bare()), Sections({Media, Mute, Keep, Search, Danger}));
        QCOMPARE(of(chat("channel", {}), bare({{"member_count", 5210}})), Sections({Media, Mute, Keep, Search, Members, Danger}));
        // What there is not yet can be written by those who may.
        const QJsonObject run = chat("group", {"admin.description", "admin.add"});
        QCOMPARE(of(run, bare()), Sections({Topic, Media, Mute, Keep, Search, Members, Danger}));
        // But not from outside.
        QCOMPARE(of(with(run, "membership", "left"), bare()), Sections({Media, Mute, Keep, Search, Danger}));
    }

    void whatTheServiceCannotDoIsNotOnThePage()
    {
        const QJsonObject run = chat("group", {"admin.description", "admin.add", "chat.leave", "chat.clear"});
        const QJsonObject group = bare({{"topic", "Dinners"}, {"member_count", 4}, {"members", QJsonArray{member("member")}}});
        QCOMPARE(of(run, bare(), without(FEATURES, {"caps", "chat_actions"})), Sections({Media, Mute, Keep, Search}));
        QCOMPARE(of(run, group, without(FEATURES, {"chat_actions"})), Sections({Topic, Media, Mute, Keep, Search, Members}));
        QCOMPARE(of(run, bare(), without(FEATURES, {"search"})), Sections({Topic, Mute, Keep, Members, Danger}));
        QCOMPARE(of(run, {}, {"details"}), Sections());
        QCOMPARE(of(run, {}, {"mute"}), Sections({Mute}));
        QCOMPARE(of(run, {}, {"storage"}), Sections({Keep}));
    }

    void onlyAccountsWithDetailsHaveThePage()
    {
        const auto all = [](const QString &) { return true; };
        QVERIFY(!details::offered(account(), all));
        QVERIFY(details::offered(account({{"details", true}}), having({"details"})));
        QVERIFY(!details::offered(account({{"details", true}}), having({})));
    }

    void onlyANumberIsCalledOne()
    {
        for (const char *number : {"+1 555 0100", "(555) 01-00", "5550100"})
            QVERIFY2(details::isNumber(number), number);
        for (const char *other : {"", "@ana", "@ana:example.org", "ana@example.org", "@1234", "+1"})
            QVERIFY2(!details::isNumber(other), other);
    }

    void eachRefusalSaysWhoseItIs()
    {
        const auto name = [](const QString &id) { return id == "ana" ? QString("Ana") : QString(); };
        QCOMPARE(details::refusals({{"refused", QJsonArray()}}, name), QString());
        QCOMPARE(details::refusals({}, name), QString());
        const QJsonArray refused{QJsonArray{"ana", "No"}, QJsonArray{"x", "Not now"}};
        QCOMPARE(details::refusals({{"refused", refused}}, name), "Ana: No\nNot now");
    }

    void onlyAnotherTextIsAskedFor()
    {
        using details::change;
        QCOMPARE(change("Family", "The family", false), "The family");
        QCOMPARE(change("Family", "  The family \n", false), "The family");
        QVERIFY(!change("Family", " Family ", false));
        // A name cannot be taken away, and a topic can.
        QVERIFY(!change("Family", "  ", false));
        QCOMPARE(change("Dinners", "", true), "");
        QVERIFY(!change("", " ", true));
    }

    // What the user wrote is on show until the daemon says something else.
    void aTextThatWasWrittenStays()
    {
        details::Line line;
        line.tell("Family");
        line.ask("Home");
        QVERIFY(line.busy());
        QCOMPARE(line.shown(), "Home");
        line.settle(false);
        QCOMPARE(line.shown(), "Family");
        line.ask("Home");
        line.settle(true);
        line.tell("Family");
        QCOMPARE(line.shown(), "Home");
        line.tell("Home, sweet home");
        QCOMPARE(line.shown(), "Home, sweet home");
        // It was told before the answer came.
        line.ask("Home");
        line.tell("Ours");
        line.settle(true);
        QCOMPARE(line.shown(), "Ours");
    }

    void eachActWithAMemberHasItsGate()
    {
        const QJsonArray all{"admin.roles", "admin.remove", "admin.add"};
        const QJsonObject ana = member("member");
        QCOMPARE(acts(all, ana), Acts({Act::Message, Act::MakeAdmin, Act::Remove}));
        QCOMPARE(acts(all, member("admin")), Acts({Act::Message, Act::NoAdmin, Act::Remove}));
        QCOMPARE(acts(all, member("restricted")), Acts({Act::Message, Act::Remove}));
        // Those who are not in it.
        for (const char *role : {"banned", "invited", "requested", "left"})
            QCOMPARE(acts(all, member(role)), Acts({Act::Message}));
        QCOMPARE(acts({"admin.roles"}, ana), Acts({Act::Message, Act::MakeAdmin}));
        QCOMPARE(acts({"admin.remove"}, ana), Acts({Act::Message, Act::Remove}));
        QCOMPARE(acts({}, ana), Acts({Act::Message}));
        QCOMPARE(acts({"admin.add", "admin.name", "admin.description"}, ana), Acts({Act::Message}));
        // What the service lacks.
        QCOMPARE(acts(all, ana, {"contacts"}), Acts({Act::Message}));
        QCOMPARE(acts(all, ana, {"caps"}), Acts({Act::MakeAdmin, Act::Remove}));
        QCOMPARE(acts(all, ana, {}), Acts());
        // And what the account does.
        QCOMPARE(members::acts(account(), chat("group", {}), ana, having(FEATURES)), Acts());
    }

    void nothingIsDoneToOneselfNorToTheOwner()
    {
        const QJsonArray all{"admin.roles", "admin.remove"};
        for (const char *role : {"member", "admin", "owner"})
            QCOMPARE(acts(all, with(member(role), "me", true)), Acts());
        QCOMPARE(acts(all, member("owner")), Acts());
        QCOMPARE(acts(all, with(member("owner"), "admin", true)), Acts());
    }

    void theOwnerAndTheAdminsHaveAMark()
    {
        QCOMPARE(members::mark(member("owner")), text("Owner"));
        QCOMPARE(members::mark(member("admin")), text("Admin"));
        QCOMPARE(members::mark(member("member")), QString());
        QCOMPARE(members::mark(member("restricted")), QString());
        // As an older service says it.
        QCOMPARE(members::mark(with(member("member"), "admin", true)), text("Admin"));
        QCOMPARE(members::mark({{"id", "x"}, {"admin", true}}), text("Admin"));
    }

    void aListThatIsCutShortSaysSo()
    {
        QCOMPARE(members::partly(200, 1284), 1284);
        QVERIFY(!members::partly(3, 3));
        QVERIFY(!members::partly(3, 2));
        QVERIFY(!members::partly(3, 0));
        // As in a channel, which says how many there are and not who.
        QVERIFY(!members::partly(0, 5210));
    }

    void aMemberIsFoundByNameAndByNumber()
    {
        const QJsonObject elena = with(member("member", "e", "Élena Brandt"), "detail", "+49 30 555 0100");
        for (const char *query : {"elena", "BRANDT", "Élena b", "555 01", ""})
            QVERIFY2(members::matches(elena, search::wanted(query)), query);
        QVERIFY(!members::matches(elena, search::wanted("ana")));
        const QJsonObject me = with(member("member", "me", "Demo"), "me", true);
        QVERIFY(members::matches(me, search::wanted(text("You"))) && members::matches(me, search::wanted("demo")) && !members::matches(me, search::wanted("elena")));
    }

    // The rows of those who stay are not made again.
    void theListFollowsWhoIsThere()
    {
        MemberList list;
        QSignalSpy reset(&list, &MemberList::modelReset), moved(&list, &MemberList::rowsMoved), changed(&list, &MemberList::dataChanged);
        const auto able = [](const QJsonObject &one) { return !one["me"].toBool(); };
        const QJsonObject ana = member("member"), ben = member("member", "ben", "Ben"), cleo = member("member", "cleo", "Cleo");
        list.show({ana, ben, ben}, able);
        QCOMPARE(idsOf(list), QStringList({"ana", "ben"}));
        list.setBusy("ben", true);
        changed.clear();
        list.show({member("admin", "ben", "Ben"), cleo, ana}, able);
        QCOMPARE(idsOf(list), QStringList({"ben", "cleo", "ana"}));
        QCOMPARE(moved.size(), 1);
        QCOMPARE(changed.size(), 1);
        QCOMPARE(list.index(0).data(MemberList::MarkRole), text("Admin"));
        QVERIFY(list.index(0).data(MemberList::BusyRole).toBool());
        list.show({cleo}, able);
        QCOMPARE(idsOf(list), QStringList{"cleo"});
        QCOMPARE(reset.size(), 0);
        QVERIFY(!list.many() && !list.nothing());

        QJsonArray many;
        for (int i = 0; i < members::MANY; ++i)
            many.append(member("member", QStringLiteral("m%1").arg(i), QStringLiteral("Member %1").arg(i)));
        list.show(many, able);
        QVERIFY(list.many());
        list.setQuery("member 1");
        QCOMPARE(list.rowCount(), 11);
        list.setQuery("nobody");
        QVERIFY(list.nothing());
        // The field goes, and what was written there with it.
        list.show({ana}, able);
        QCOMPARE(list.query(), QString());
        QCOMPARE(idsOf(list), QStringList{"ana"});
    }

    void thePageIsAboutTheChatOnScreen()
    {
        Page page;
        QVERIFY(!page.info.offered());
        page.show();
        QVERIFY(page.info.offered());
        QCOMPARE(page.info.sections(), QStringList({"topic", "media", "mute", "keep", "search", "members", "danger"}));
        QCOMPARE(page.info.name(), "Family");
        QCOMPARE(page.info.topic(), "Dinners");
        QCOMPARE(page.info.connection(), "WhatsApp · a@example");
        QCOMPARE(page.info.heading(), textWith("{} members", "3"));
        QCOMPARE(page.info.note(), QString());
        QVERIFY(page.info.renames() && page.info.describes() && page.info.adds());
        QCOMPARE(idsOf(*page.info.members()), QStringList({"me", "ana", "ben"}));
        // The entries that lose something, which its menu has as well.
        QStringList danger;
        for (const QVariant &one : page.info.danger())
            danger.append(one.toMap()["name"].toString());
        QCOMPARE(danger, QStringList({"clear-here", "leave", "delete-and-leave"}));

        // The rights of the user went.
        QSignalSpy again(&page.info, &ChatDetails::dangerChanged);
        page.say(chat("group", {"chat.leave"}));
        QTRY_VERIFY(!page.info.renames());
        QCOMPARE(page.info.actsOf("ana").size(), 1);
        QCOMPARE(again.size(), 0);

        // Another chat, of which nothing is known yet.
        page.known = {};
        page.say(with(chat("direct", {}), "id", "d"));
        QTRY_VERIFY(page.stage.chats.contains({"a", "d"}));
        page.stage.chat.show(page.stage.chats.find({"a", "d"}));
        QCOMPARE(page.info.sections(), QStringList({"media", "mute", "keep", "search", "danger"}));
        QCOMPARE(page.info.members()->rowCount(), 0);
        QTRY_COMPARE(page.toasts, QStringList{text("Could not load the list")});
    }

    // Only what was asked for last says how it is.
    void theLastQuestionCounts()
    {
        Page page;
        page.stage.peer.answer = [](const QString &method, const QJsonObject &) {
            return method == "chat_details" ? QJsonObject() : QJsonObject{{"reply", "messages"}, {"messages", QJsonArray()}, {"more", false}};
        };
        page.stage.chat.show(page.stage.chats.find({"a", "c"}));
        QTRY_COMPARE(page.inquiries(), 1);
        const qint64 first = page.stage.peer.idOf("chat_details");
        page.info.open();
        page.info.ask();
        QTRY_COMPARE(page.inquiries(), 2);
        page.stage.peer.reply(page.stage.peer.idOf("chat_details"), {{"reply", "chat_details"}, {"details", bare({{"topic", "New"}})}});
        QTRY_COMPARE(page.info.topic(), "New");
        page.stage.peer.reply(first, {{"reply", "chat_details"}, {"details", bare({{"topic", "Old"}})}});
        QTest::qWait(30);
        QCOMPARE(page.info.topic(), "New");
    }

    void theGroupGetsAnotherName()
    {
        Page page;
        page.show();
        const qsizetype before = page.inquiries();
        page.info.rename("  Family ");
        page.info.rename(" Home ");
        QVERIFY(page.info.naming());
        QCOMPARE(page.info.name(), "Home");
        // One at a time.
        page.info.rename("House");
        QTRY_VERIFY(!page.info.naming());
        QCOMPARE(page.asked(), QList<QJsonObject>({{{"do", "rename"}, {"name", "Home"}}}));
        QCOMPARE(page.info.name(), "Home");
        QTRY_COMPARE(page.inquiries(), before + 1);
        page.say(with(chat("group", RUNS), "name", "Home!"));
        QTRY_COMPARE(page.info.name(), "Home!");

        page.answer = {{"reply", "error"}, {"message", "Not now"}};
        page.info.describe("");
        QVERIFY(page.info.describing());
        QCOMPARE(page.info.topic(), QString());
        QTRY_COMPARE(page.toasts, QStringList{text("Could not change the chat")});
        QCOMPARE(page.info.topic(), "Dinners");
        QCOMPARE(page.asked().last(), QJsonObject({{"do", "describe"}, {"text", ""}}));
    }

    void whatIsDoneWithAMemberGoesToTheService()
    {
        Page page;
        page.show();
        const auto names = [&](const char *id) {
            QStringList out;
            for (const QVariant &one : page.info.actsOf(QLatin1String(id)))
                out.append(one.toMap()["name"].toString());
            return out;
        };
        QCOMPARE(names("ana"), QStringList({"message", "no-admin", "remove"}));
        QCOMPARE(names("ben"), QStringList({"message", "make-admin", "remove"}));
        QCOMPARE(names("me"), QStringList());
        QCOMPARE(page.info.questionOf("ben", "make-admin"), QVariantMap());
        QCOMPARE(page.info.questionOf("ben", "remove")["title"], textWith("Remove {} from the group?", "Ben"));

        const qsizetype before = page.inquiries();
        page.info.run("a", "c", "ben", "make-admin");
        QVERIFY(page.info.members()->isBusy("ben"));
        QCOMPARE(names("ben"), QStringList());
        QTRY_VERIFY(!page.info.members()->isBusy("ben"));
        QTRY_COMPARE(page.inquiries(), before + 1);
        const QJsonObject role{{"do", "role"}, {"user", "ben"}, {"role", "admin"}, {"rights", QJsonValue()}, {"tag", QJsonValue()}, {"password", QJsonValue()}};
        QCOMPARE(page.asked(), QList<QJsonObject>{role});

        // What the network refuses is said with its reason.
        page.answers({{"refused", QJsonArray{QJsonArray{"ana", "Only the owner can do that"}}}});
        page.info.run("a", "c", "ana", "remove");
        QTRY_COMPARE(page.toasts, QStringList{"Ana: " + daemonText("Only the owner can do that")});
        QCOMPARE(page.asked().last(), QJsonObject({{"do", "remove"}, {"users", QJsonArray{"ana"}}, {"delete_messages", false}}));

        // Not with what is not possible, nor from another chat.
        const qsizetype so_far = page.asked().size();
        page.info.run("a", "c", "me", "remove");
        page.info.run("a", "c", "ben", "no-admin");
        page.info.run("a", "d", "ben", "remove");
        QTest::qWait(30);
        QCOMPARE(page.asked().size(), so_far);
    }

    void aMemberIsWrittenToAlone()
    {
        Page page;
        page.show();
        QSignalSpy begun(&page.info, &ChatDetails::begun);
        page.info.run("a", "c", "ben", "message");
        QTRY_COMPARE(begun, QList<QVariantList>({{"a", "ben"}}));
        QVERIFY(page.stage.chats.contains({"a", "ben"}));
        // The page is gone by then: the user is somewhere else.
        page.info.run("a", "c", "ana", "message");
        page.info.close();
        QTRY_VERIFY(!page.info.members()->isBusy("ana"));
        QCOMPARE(begun.size(), 1);
    }

    void aGroupIsLeftOnce()
    {
        Page page;
        page.show();
        QSignalSpy left(&page.stage.chat, &Conversation::left);
        QVERIFY(page.stage.chat.writes());
        const qsizetype before = page.inquiries();
        const QJsonObject gone = with(chat("group", RUNS), "membership", "left");
        page.say(gone);
        QTRY_COMPARE(left.size(), 1);
        QVERIFY(!page.stage.chat.writes());
        // Nobody greets there.
        QCOMPARE(page.stage.chat.says(), QString());
        QVERIFY(!page.info.renames() && !page.info.adds());
        // There is one less.
        QTRY_COMPARE(page.inquiries(), before + 1);
        page.say(with(gone, "name", "Home"));
        QTRY_COMPARE(page.info.name(), "Home");
        QCOMPARE(left.size(), 1);
        // It is a member again.
        page.say(chat("group", RUNS));
        QTRY_VERIFY(page.stage.chat.writes());
        QCOMPARE(left.size(), 1);
    }

    void contactsWhoAreNotInItAreAdded()
    {
        Page page;
        page.known["members"] = QJsonArray{member("member"), with(member("member", "ben", "Ben"), "detail", "+1 555 0102")};
        const auto contact = [](const char *id, const char *name, const QJsonValue &detail) { return QJsonObject{{"id", id}, {"name", name}, {"detail", detail}, {"avatar", QJsonValue()}}; };
        page.contacts = {contact("ana", "Ana", {}), contact("other", "Ben", "+1 555 0102"), contact("cleo", "Cleo", {}), contact("vera", "Vera", {})};
        page.show();
        QSignalSpy done(&page.adding, &Adding::done);
        page.adding.open();
        QTRY_VERIFY(!page.adding.people()->busy());
        QCOMPARE(idsOf(*page.adding.people(), People::ContactRole), QStringList({"cleo", "vera"}));
        QVERIFY(!page.adding.complete());
        page.adding.people()->turn("cleo");
        QVERIFY(page.adding.complete());

        // Nobody came in: others can be chosen.
        page.answers({{"refused", QJsonArray{QJsonArray{"cleo", "Not now"}}}});
        const qsizetype before = page.inquiries();
        page.adding.add();
        QVERIFY(!page.adding.complete());
        QTRY_COMPARE(page.toasts, QStringList{"Cleo: Not now"});
        QTRY_COMPARE(page.inquiries(), before + 1);
        QCOMPARE(page.asked().last(), QJsonObject({{"do", "add"}, {"users", QJsonArray{"cleo"}}, {"history", false}}));
        QCOMPARE(done.size(), 0);

        // One came in, and the other can only be invited.
        page.toasts.clear();
        page.adding.people()->turn("vera");
        page.answers({{"invite", QJsonArray{contact("vera", "Vera", {})}}});
        page.adding.add();
        QTRY_COMPARE(page.adding.invited().size(), 1);
        QCOMPARE(page.adding.invited().first().toMap()["name"], "Vera");
        QCOMPARE(done.size(), 0);
        // The invitation is refused once, and sent then.
        page.answers({{"refused", QJsonArray{QJsonArray{"vera", "Not now"}}}});
        page.adding.invite("vera");
        QCOMPARE(page.adding.invitations()["vera"], "busy");
        QTRY_COMPARE(page.toasts, QStringList{"Vera: Not now"});
        QCOMPARE(page.adding.invitations()["vera"], "");
        page.answers({});
        page.adding.invite("vera");
        QTRY_COMPARE(page.adding.invitations()["vera"], "sent");
        const qsizetype sent = page.asked().size();
        page.adding.invite("vera");
        QTest::qWait(30);
        QCOMPARE(page.asked().size(), sent);
        QCOMPARE(page.asked().last(), QJsonObject({{"do", "invite"}, {"users", QJsonArray{"vera"}}}));

        // All came in.
        page.adding.open();
        QCOMPARE(page.adding.invited().size(), 0);
        QTRY_VERIFY(!page.adding.people()->busy());
        page.adding.people()->turn("cleo");
        page.adding.add();
        QTRY_COMPARE(done.size(), 1);
    }

    // The answer comes when the sheet is gone.
    void whoIsToBeInvitedIsToldWithoutTheSheet()
    {
        Page page;
        const auto contact = [](const char *id, const char *name) { return QJsonObject{{"id", id}, {"name", name}}; };
        page.contacts = {contact("vera", "Vera"), contact("cleo", "Cleo")};
        page.show();
        page.adding.open();
        QTRY_VERIFY(!page.adding.people()->busy());
        page.adding.people()->turn("vera");
        page.answers({{"invite", QJsonArray{contact("vera", "Vera"), contact("cleo", "Cleo")}}});
        page.adding.add();
        page.adding.close();
        QTRY_COMPARE(page.toasts, QStringList({textWith("{} can only be invited", "Vera"), textWith("{} can only be invited", "Cleo")}));
        QCOMPARE(page.adding.invited().size(), 0);
    }

    void theSheetGoesWithTheGroup()
    {
        Page page;
        page.say(with(chat("group", RUNS), "id", "d"));
        page.show();
        QSignalSpy done(&page.adding, &Adding::done);
        page.adding.open();
        // The same one, under another id.
        page.stage.peer.say({{"event", "chat_renamed"}, {"account", "a"}, {"old", "c"}, {"chat", with(chat("group", RUNS), "id", "e")}});
        QTRY_COMPARE(page.stage.chat.chat(), "e");
        QCOMPARE(done.size(), 0);
        page.say(with(with(chat("group", RUNS), "id", "e"), "membership", "removed"));
        QTRY_COMPARE(done.size(), 1);
        page.adding.open();
        page.stage.chat.show(page.stage.chats.find({"a", "d"}));
        QCOMPARE(done.size(), 2);
    }
};

CONFLUENCE_TEST(DetailsTest, "details")
#include "details.moc"
