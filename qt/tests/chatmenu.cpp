// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#include "ChatMenu.h"

#include "Stage.h"
#include "Tests.h"
#include "Texts.h"

#include <QDateTime>

using enum chatmenu::Entry;

// What can be done with a chat, and what is asked before. The cases are those
// of the GTK interface, by the same names.
class ChatMenuTest : public QObject
{
    Q_OBJECT
    using Entries = QList<chatmenu::Entry>;
    using Gates = chatmenu::Gates;

    static inline const Gates EVERY{true, true, true};
    static inline const QStringList CAPS{"chat.clear", "chat.block", "chat.leave", "chat.delete_all", "chat.clear_all"};

    // An account whose network can do everything there is, but for what is
    // `gone`.
    static QJsonObject able(const char *gone = "")
    {
        QJsonObject features{{"pin", true}, {"archive", true}, {"delete_chat", true}};
        features[QLatin1String(gone)] = false;
        return {{"id", "a"}, {"protocol", "whatsapp"}, {"features", features}, {"caps", QJsonArray{}}};
    }
    static QJsonObject chat(const char *kind, QStringList caps = CAPS, const char *gone = "")
    {
        caps.removeAll(QLatin1String(gone));
        return {{"account", "a"}, {"id", "c"}, {"name", "Ana"}, {"kind", kind}, {"caps", QJsonArray::fromStringList(caps)}, {"membership", "member"}};
    }
    static QJsonObject with(QJsonObject chat, const char *key, const QJsonValue &value)
    {
        chat[QLatin1String(key)] = value;
        return chat;
    }
    static Entries of(const QJsonObject &chat, const QJsonObject &account = able(), const Gates &has = EVERY) { return chatmenu::entries(account, chat, has); }
    static Entries missing(const Entries &from, const Entries &left)
    {
        Entries out;
        for (const chatmenu::Entry entry : from)
            if (!left.contains(entry))
                out.append(entry);
        return out;
    }
    static chatmenu::Question ask(chatmenu::Entry entry, const QJsonObject &chat) { return *chatmenu::question(entry, able(), chat, "WhatsApp"); }
    static QString text(const char *english) { return ::text(QString::fromUtf8(english)); }

private Q_SLOTS:
    // The menu of the open conversation.
    void onlyWhatTheServiceCanDoIsInTheMenu()
    {
        const QStringList all{"search", "media", "mute", "keep-media", "details", "appearance"};
        QCOMPARE(chatmenu::ofOpen(of(chat("direct")), true, true, true), all);
        QCOMPARE(chatmenu::ofOpen(of(with(chat("direct"), "muted", true)), true, true, true)[2], "unmute");
        QCOMPARE(chatmenu::ofOpen({}, false, false, false), QStringList{"appearance"});
        QCOMPARE(chatmenu::ofOpen(of(chat("group"), able(), {.mute = true}), false, false, false), QStringList({"mute", "appearance"}));

        // Only what the daemon says it has.
        Stage stage({"search", "mute"});
        ChatActs acts(&stage.link, &stage.accounts, &stage.chats);
        stage.peer.say({{"event", "account"}, {"account", able()}});
        stage.peer.say({{"event", "chat"}, {"chat", chat("direct")}});
        QTRY_VERIFY(!stage.accounts.empty() && stage.chats.contains({"a", "c"}));
        QCOMPARE(acts.ofOpen("a", "c"), QStringList({"search", "media", "mute", "appearance"}));
    }

    // What the page about a chat has at its end.
    void whatLosesSomethingIsAtTheEndOfThePage()
    {
        QCOMPARE(chatmenu::danger(of(chat("direct")), EVERY), Entries({Clear, Block, Delete}));
        QCOMPARE(chatmenu::danger(of(chat("group")), EVERY), Entries({Clear, Leave, DeleteAndLeave, DeleteForEveryone}));
        // And the way back from what cannot be found anywhere else.
        QCOMPARE(chatmenu::danger(of(with(chat("direct"), "blocked", true)), EVERY), Entries({Clear, Unblock, Delete}));
        QCOMPARE(chatmenu::danger(of(with(chat("group"), "membership", "left")), EVERY), Entries({Clear, Delete, DeleteForEveryone}));
        const Gates older{.mute = true, .chats = true};
        QCOMPARE(chatmenu::danger(of(chat("direct"), able(), older), older), Entries());
    }

    void theEntriesComeInTheirOrder()
    {
        QCOMPARE(of(chat("direct")), Entries({Unread, Pin, Mute, Archive, Clear, Block, Delete}));
        const Entries group{Unread, Pin, Mute, Archive, Clear, Leave, DeleteAndLeave, DeleteForEveryone};
        QCOMPARE(of(chat("group")), group);
        QCOMPARE(of(chat("channel")), group);
        // Each one has its way back.
        QJsonObject on = chat("direct");
        for (const char *state : {"pinned", "muted", "archived", "blocked"})
            on[QLatin1String(state)] = true;
        on["unread"] = 3;
        QCOMPARE(of(on), Entries({Read, Unpin, Unmute, Unarchive, Clear, Unblock, Delete}));
        // Every one has a name of its own, a text and an icon.
        QStringList names;
        for (const chatmenu::Entry entry : chatmenu::ALL) {
            QVERIFY(!names.contains(chatmenu::name(entry)));
            names.append(chatmenu::name(entry));
            QVERIFY(!chatmenu::label(entry).isEmpty() && !chatmenu::icon(entry).isEmpty());
        }
    }

    void eachEntryHasItsGate()
    {
        const Entries direct = of(chat("direct")), group = of(chat("group"));
        // What the daemon must have.
        const struct {
            Gates has;
            Entries direct, group;
        } services[] = {
            {{false, true, true}, {Mute}, {Mute}},
            {{true, false, true}, {Pin, Archive, Delete}, {Pin, Archive, DeleteAndLeave, DeleteForEveryone}},
            {{true, true, false}, {Unread, Clear, Block}, {Unread, Clear, Leave, DeleteAndLeave, DeleteForEveryone}},
        };
        for (const auto &one : services) {
            QCOMPARE(missing(direct, of(chat("direct"), able(), one.has)), one.direct);
            QCOMPARE(missing(group, of(chat("group"), able(), one.has)), one.group);
        }
        // What the network must.
        const struct {
            const char *gone;
            Entries direct, group;
        } networks[] = {{"pin", {Pin}, {Pin}}, {"archive", {Archive}, {Archive}}, {"delete_chat", {Delete}, {DeleteAndLeave}}};
        for (const auto &one : networks) {
            QCOMPARE(missing(direct, of(chat("direct"), able(one.gone))), one.direct);
            QCOMPARE(missing(group, of(chat("group"), able(one.gone))), one.group);
        }
        // What the chat must allow.
        QCOMPARE(missing(direct, of(chat("direct", CAPS, "chat.block"))), Entries{Block});
        QCOMPARE(missing(group, of(chat("group", CAPS, "chat.leave"))), Entries({Leave, DeleteAndLeave}));
        QCOMPARE(missing(group, of(chat("group", CAPS, "chat.delete_all"))), Entries{DeleteForEveryone});
        // Without it a chat is only emptied here.
        for (const char *kind : {"direct", "group"}) {
            const Entries left = of(chat(kind, CAPS, "chat.clear"));
            QVERIFY(left.contains(ClearHere) && !left.contains(Clear));
        }
        // One that says nothing allows what its account does.
        const QJsonObject silent = with(chat("direct"), "caps", QJsonValue::Null);
        QVERIFY(!of(silent).contains(Block));
        QVERIFY(of(silent, with(able(), "caps", QJsonArray{"chat.block"})).contains(Block));
        // An older daemon has none of it but for reading.
        QCOMPARE(of(chat("direct"), able(), {}), Entries());
        QCOMPARE(of(with(chat("direct"), "unread", 1), able(), {}), Entries{Read});
    }

    void aChatIsMarkedReadOrUnreadByWhatItIs()
    {
        QCOMPARE(of(chat("direct")).first(), Unread);
        QCOMPARE(of(with(chat("direct"), "unread", 1)).first(), Read);
        QCOMPARE(of(with(chat("direct"), "marked_unread", true)).first(), Read);
    }

    void aGroupIsLeftBeforeItIsDeleted()
    {
        const auto ends = [](const char *membership) {
            Entries out;
            for (const chatmenu::Entry entry : of(with(chat("group", {"chat.clear", "chat.leave", "chat.block"}), "membership", membership)))
                if (Entries({Leave, DeleteAndLeave, Delete, Block, Unblock}).contains(entry))
                    out.append(entry);
            return out;
        };
        QCOMPARE(ends("member"), Entries({Leave, DeleteAndLeave}));
        for (const char *left : {"left", "removed", "banned"})
            QCOMPARE(ends(left), Entries{Delete});
        // One that was never joined is neither.
        for (const char *other : {"invited", "requested", "visitor"})
            QCOMPARE(ends(other), Entries());
    }

    void aChoiceBecomesARequest()
    {
        const auto of = [](chatmenu::Entry entry, bool everyone = false) { return chatmenu::request(entry, chat("direct"), everyone); };
        const auto about = [](const char *method, QJsonObject more = {}) {
            more["method"] = method;
            more["account"] = "a";
            more["chat"] = "c";
            return more;
        };
        QCOMPARE(of(Read), about("mark_read"));
        QCOMPARE(of(Unread), about("set_chat_unread", {{"unread", true}}));
        QCOMPARE(of(Pin), about("set_chat_pinned", {{"pinned", true}}));
        QCOMPARE(of(Unpin), about("set_chat_pinned", {{"pinned", false}}));
        QCOMPARE(of(Unmute), about("set_chat_muted", {{"until", QJsonValue::Null}, {"everyone", false}}));
        QCOMPARE(of(Archive), about("set_chat_archived", {{"archived", true}}));
        QCOMPARE(of(Unarchive), about("set_chat_archived", {{"archived", false}}));
        QCOMPARE(of(Block), QJsonObject({{"method", "set_blocked"}, {"account", "a"}, {"user", "c"}, {"blocked", true}}));
        QCOMPARE(of(Unblock), QJsonObject({{"method", "set_blocked"}, {"account", "a"}, {"user", "c"}, {"blocked", false}}));
        QCOMPARE(of(Leave), about("leave_chat", {{"delete", false}}));
        QCOMPARE(of(DeleteAndLeave), about("leave_chat", {{"delete", true}}));
        QCOMPARE(of(Delete), about("delete_chat", {{"for_everyone", false}}));
        QCOMPARE(of(DeleteForEveryone), about("delete_chat", {{"for_everyone", true}}));
        // The tick of a question counts only where there is one.
        QCOMPARE(of(Clear, true), about("clear_chat", {{"for_everyone", true}, {"keep_starred", false}}));
        QCOMPARE(of(ClearHere, true), about("clear_chat", {{"for_everyone", false}, {"keep_starred", false}}));
        QCOMPARE(of(Delete, true), about("delete_chat", {{"for_everyone", true}}));
        // A time is chosen first.
        QCOMPARE(of(Mute), QJsonObject());
        const auto until = [](chatmenu::Span span) { return chatmenu::mute(span, chat("direct"), 1'000)["until"].toInteger(-1); };
        QCOMPARE(until(chatmenu::Span::Hours8), 28'801'000);
        QCOMPARE(until(chatmenu::Span::Week), 604'801'000);
        QCOMPARE(until(chatmenu::Span::Always), 0);
    }

    void eachActThatLosesSomethingIsAskedAbout()
    {
        const auto fill = [](const char *english, const char *name) { return textWith(QString::fromUtf8(english), QString::fromUtf8(name)); };
        const QJsonObject ana = chat("direct", {}), club = with(chat("group", {}), "name", "Club");
        const auto leaving = [](const char *what) { return text("You will leave the group.") + ' ' + text(what); };
        QCOMPARE(ask(Clear, ana), (chatmenu::Question{text("Clear this chat?"), fill("The messages are removed from {} on all your devices.", "WhatsApp"), text("Clear"), {}, {}}));
        QCOMPARE(ask(ClearHere, ana),
            (chatmenu::Question{text("Clear this chat?"), fill("The messages are removed from this device only. {} keeps them.", "WhatsApp"), text("Clear"), {}, {}}));
        QCOMPARE(ask(Block, ana), (chatmenu::Question{fill("Block {}?", "Ana"), fill("They will not be able to call you or write to you on {}.", "WhatsApp"), text("Block"), {}, {}}));
        QCOMPARE(ask(Delete, ana),
            (chatmenu::Question{text("Delete this chat?"), fill("It leaves your chat list on {} too. The other side keeps their copy.", "WhatsApp"), text("Delete"), {}, {}}));
        QCOMPARE(ask(Leave, club), (chatmenu::Question{fill("Leave {}?", "Club"), leaving("It stays in your list."), text("Leave"), {}, {}}));
        QCOMPARE(ask(DeleteAndLeave, club),
            (chatmenu::Question{fill("Delete and leave {}?", "Club"), leaving("It will be removed from your list on all your devices."), text("Delete and leave"), {}, {}}));
        QCOMPARE(ask(DeleteForEveryone, club),
            (chatmenu::Question{fill("Delete {} for everyone?", "Club"),
                leaving("The group and its messages are deleted for every member. This cannot be undone."), text("Delete for everyone"), {}, {}}));
    }

    void leavingOrDeletingAGroupAlwaysSaysSo()
    {
        for (const chatmenu::Entry entry : {Leave, DeleteAndLeave, DeleteForEveryone})
            QVERIFY(ask(entry, chat("group", {})).body.startsWith(text("You will leave the group.")));
    }

    void theOtherSideIsOfferedOnlyWhereTheChatAllowsIt()
    {
        const QJsonObject ana = chat("direct", {"chat.clear_all", "chat.delete_all"});
        const QString also = textWith("Also for {}", "Ana");
        QCOMPARE(ask(Clear, ana).tick, also);
        QCOMPARE(ask(Clear, ana).ticked, "");
        // What is only emptied here stays there.
        QCOMPARE(ask(ClearHere, ana).tick, "");
        const chatmenu::Question question = ask(Delete, ana);
        QCOMPARE(question.tick, also);
        // The first sentence stays, and the other one would not be true.
        const QString first = question.body.section(". ", 0, 0);
        QCOMPARE(question.ticked, first + ". " + textWith("It is deleted for {} too.", "Ana"));

        QCOMPARE(ask(Clear, chat("direct", {"chat.delete_all"})).tick, "");
        QCOMPARE(ask(Delete, chat("direct", {"chat.clear_all"})).tick, "");
        QCOMPARE(ask(Delete, chat("direct", {"chat.clear_all"})).ticked, "");
        // A group is deleted for everyone by an entry of its own.
        QCOMPARE(ask(Delete, chat("group", {"chat.delete_all"})).tick, "");
    }

    void whatCanBeTakenBackIsDoneAtOnce()
    {
        for (const chatmenu::Entry entry : chatmenu::ALL)
            QCOMPARE(chatmenu::question(entry, able(), chat("direct"), "WhatsApp").has_value(), chatmenu::loses(entry));
        QVERIFY(!chatmenu::loses(Unblock) && !chatmenu::loses(Mute));
    }

    // What QML gets of it, and what goes to the daemon.
    void anEntryIsDoneWithTheChatAsItIsByNow()
    {
        Stage stage({"mute", "chats", "chat_actions"});
        ChatActs acts(&stage.link, &stage.accounts, &stage.chats);
        QStringList toasts;
        QList<Again> again;
        connect(&acts, &ChatActs::failed, this, [&](const QString &text, const Again &once) {
            toasts.append(text);
            again.append(once);
        });
        stage.accounts.replace({able()});
        stage.chats.replace({chat("direct")});
        stage.peer.answer = [](const QString &method, const QJsonObject &) {
            return method == "set_chat_pinned" ? QJsonObject{{"reply", "error"}, {"message", "no connection"}} : QJsonObject{{"reply", "ok"}};
        };

        QStringList names;
        const QVariantList entries = acts.entriesOf("a", "c");
        for (const QVariant &entry : entries)
            names.append(entry.toMap()["name"].toString());
        QCOMPARE(names, QStringList({"unread", "pin", "mute", "archive", "clear", "block", "delete"}));
        QCOMPARE(entries[2].toMap()["spans"].toList().size(), 3);
        QVERIFY(!entries[1].toMap().contains("spans") && !entries[1].toMap()["danger"].toBool() && entries[6].toMap()["danger"].toBool());

        QVERIFY(acts.questionOf("a", "c", "archive").isEmpty());
        const QVariantMap question = acts.questionOf("a", "c", "delete");
        QCOMPARE(question["title"].toString(), text("Delete this chat?"));
        QVERIFY(question["text"].toString().contains("WhatsApp"));
        QCOMPARE(question["tick"].toString(), textWith("Also for {}", "Ana"));

        acts.run("a", "c", "delete", true);
        QTRY_COMPARE(stage.peer.asked("delete_chat").size(), 1);
        QVERIFY(stage.peer.asked("delete_chat").first()["for_everyone"].toBool());
        // Nothing changes before the daemon says so.
        QCOMPARE(stage.chats.rowCount(), 1);

        const qint64 now = QDateTime::currentMSecsSinceEpoch();
        acts.mute("a", "c", 0);
        QTRY_COMPARE(stage.peer.asked("set_chat_muted").size(), 1);
        QVERIFY(std::abs(stage.peer.asked("set_chat_muted").first()["until"].toInteger() - now - 28'800'000) < 5'000);

        // A refusal is told, in the language of the interface.
        acts.run("a", "c", "pin");
        QTRY_COMPARE(toasts, QStringList{text("Could not change the chat") + ": " + text("no connection")});
        // That may pass, and it can be asked for once more.
        QVERIFY(again.first());
        again.first()();
        QTRY_COMPARE(stage.peer.asked("set_chat_pinned").size(), 2);

        // What is no longer offered is not done, and neither is anything with a
        // chat that is gone.
        stage.peer.say({{"event", "chat"}, {"chat", with(chat("direct"), "archived", true)}});
        QTRY_VERIFY(stage.chats.find({"a", "c"})["archived"].toBool());
        acts.run("a", "c", "archive");
        stage.peer.say({{"event", "chat_removed"}, {"account", "a"}, {"chat", "c"}});
        QTRY_VERIFY(!stage.chats.contains({"a", "c"}));
        acts.run("a", "c", "clear");
        acts.mute("a", "c", 1);
        QVERIFY(acts.entriesOf("a", "c").isEmpty());
        QTest::qWait(50);
        QCOMPARE(stage.peer.asked("set_chat_archived").size() + stage.peer.asked("clear_chat").size(), 0);
        QCOMPARE(stage.peer.asked("set_chat_muted").size(), 1);
    }
};

CONFLUENCE_TEST(ChatMenuTest, "chatmenu")
#include "chatmenu.moc"
