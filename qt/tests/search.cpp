// SPDX-License-Identifier: MIT
#include "Everywhere.h"

#include "Fold.h"
#include "Stage.h"
#include "Settings.h"
#include "Tests.h"
#include "Texts.h"

using search::Hit;
using search::wanted;

// The search over the chat list. The cases of what it finds and in which order
// are those of the GTK interface, by the same names.
class SearchTest : public QObject
{
    Q_OBJECT
    static QJsonObject chat(const char *name, const char *preview = "", const char *kind = "direct") { return {{"name", name}, {"preview", preview}, {"kind", kind}}; }
    static QJsonObject message(const char *account, const char *id, int ts, const char *body = "sea", const char *chat = "c")
    {
        return {{"account", account}, {"chat", chat}, {"id", id}, {"ts", ts}, {"outgoing", false}, {"sender_name", "Carlos"}, {"content", QJsonObject{{"type", "text"}, {"body", body}}}};
    }
    static QStringList shown(Merge &merge)
    {
        QStringList out;
        while (const std::optional<QJsonObject> message = merge.next())
            out.append((*message)["id"].toString());
        return out;
    }
    static QStringList roles(const Everywhere &found, int role)
    {
        QStringList out;
        for (int row = 0; row < found.rowCount(); ++row)
            out.append(found.index(row).data(role).toString());
        return out;
    }
    static QJsonObject page(const QJsonArray &messages, bool more = false) { return {{"reply", "messages"}, {"messages", messages}, {"more", more}}; }

private Q_SLOTS:
    void initTestCase() { Everywhere::waitMs = 10; }

    void selectedWhatsAppOnly()
    {
        Stage stage({"search", "whatsapp_mode", "settings"});
        Settings settings(&stage.link);
        Everywhere found(&stage.link, &stage.accounts, &stage.chats, &settings);
        stage.accounts.replace({QJsonObject{{"protocol", "whatsapp"}, {"id", "web"}},
                                QJsonObject{{"protocol", "whatsapp"}, {"id", "whatsapp-native"}}});
        const auto choose = [&](const char *mode) {
            QJsonObject route{{"whatsapp", mode}, {"whatsapp_chats", true}};
            stage.link.event({{"event", "settings"}, {"settings", QJsonObject{{"accounts", route}}}});
        };
        stage.peer.answer = [](const QString &, const QJsonObject &) { return page({}); };
        choose("arton");
        stage.chats.setQuery("sea");
        QTRY_COMPARE(stage.peer.asked("search_messages").size(), 1);
        QCOMPARE(stage.peer.asked("search_messages").first()["account"].toString(), QStringLiteral("whatsapp-native"));
        choose("bridge");
        QTRY_COMPARE(stage.peer.asked("search_messages").size(), 2);
        QCOMPARE(stage.peer.asked("search_messages").last()["account"].toString(), QStringLiteral("web"));
    }

    void accentsAndCapitalsDoNotCount()
    {
        const std::pair<const char *, const char *> all[]{{"Niño", "nino"}, {"ÉLENA Íñigo", "elena inigo"}, {"e\u0301", "e"}, {"İstanbul", "istanbul"}, {"ÅSE", "ase"},
            {"Привет", "привет"}, {"😀", "😀"}};
        for (const auto &[text, folded] : all)
            QCOMPARE(search::fold(QString::fromUtf8(text)), QString::fromUtf8(folded));
        QCOMPARE(wanted("  Dos  Palabras \n"), "dos palabras");
        for (const char *query : {"nunez", "NÚÑ", " fam", "familia nu"})
            QCOMPARE(search::hit(chat("Familia Núñez"), wanted(QString::fromUtf8(query))), Hit::Named);
        QCOMPARE(search::hit(chat("nino"), wanted("niño")), Hit::Named);
        QCOMPARE(search::hit(chat("Familia Núñez"), wanted("ana")), Hit::None);
    }

    void whatWasSaidLastIsFoundTooAndComesAfterTheNames()
    {
        const QJsonObject said = chat("Family", "Mañana a las ocho");
        QCOMPARE(search::hit(said, wanted("manana")), Hit::Said);
        QVERIFY(Hit::Named > Hit::Said);
        // As it is shown: with the word for a sticker, and who sent it.
        const QJsonObject group = chat("Family", "Íñigo: 🏷", "group");
        QCOMPARE(search::hit(group, wanted("inigo")), Hit::Said);
        QCOMPARE(search::hit(group, wanted(text("Sticker"))), Hit::Said);
        // An archived one is looked at like any other.
        QJsonObject archived = said;
        archived["archived"] = true;
        QCOMPARE(search::hit(archived, wanted("family")), Hit::Named);
        // Nothing asked for finds nothing.
        QCOMPARE(search::hit(said, wanted("  ")), Hit::None);
    }

    void whatTheAccountsFoundIsOneList()
    {
        Merge merge({"a", "b"});
        QCOMPARE(merge.needed(), QList<Merge::Page>({{"a", {}}, {"b", {}}}));
        // Each is asked once.
        QVERIFY(merge.needed().isEmpty() && !merge.isOver());
        merge.took("a", {message("a", "a9", 90), message("a", "a3", 30)}, true);
        // The other one may have a newer message still.
        QCOMPARE(shown(merge), QStringList());
        merge.took("b", {message("b", "b7", 70), message("b", "b3", 30), message("b", "b1", 10)}, false);
        // After the last one known of an account, another may come between.
        QCOMPARE(shown(merge), QStringList({"a9", "b7", "a3"}));
        QCOMPARE(merge.needed(), QList<Merge::Page>({{"a", {30, "a3"}}}));
        merge.took("a", {message("a", "a2", 20)}, false);
        QCOMPARE(shown(merge), QStringList({"b3", "a2", "b1"}));
        QVERIFY(merge.isOver() && merge.needed().isEmpty());
    }

    void whatWasFoundFollowsAnEditAndADeletion()
    {
        const auto said = [](const char *id, const QJsonObject &content) {
            QJsonObject out = message("a", id, 10);
            out["content"] = content;
            return out;
        };
        const auto text = [&said](const char *id, const char *body) { return said(id, {{"type", "text"}, {"body", QString::fromUtf8(body)}}); };
        const QJsonObject edited = text("m1", "GO\u00a0back"), photo = said("m4", {{"type", "media"}, {"media", "image"}, {"caption", "Go back there"}});
        const QJsonArray now{text("m1", "Nothing"), edited, text("m2", "Something else"), said("m3", {{"type", "deleted"}}), photo};
        const auto became = [&now](const char *id, const char *query) { return search::fateOf(QString::fromLatin1(id), now, QString::fromLatin1(query)); };
        // The last word counts.
        QCOMPARE(became("m1", "go").kind, search::Fate::Told);
        QCOMPARE(became("m1", "go").message, edited);
        QCOMPARE(became("m2", "go").kind, search::Fate::Gone);
        QCOMPARE(became("m3", "go").kind, search::Fate::Gone);
        QCOMPARE(became("m4", "BACK there").message, photo);
        QCOMPARE(became("m4", "BACK there").kind, search::Fate::Told);
        // Nothing was said of this one.
        QCOMPARE(became("m9", "go").kind, search::Fate::Same);

        // The same for those that wait to be shown.
        Merge merge({"a"});
        merge.needed();
        merge.took("a", {message("a", "a3", 30), message("a", "a2", 20), message("a", "a1", 10)}, false);
        merge.retain([](QJsonObject &message) {
            message["id"] = message["id"].toString() + '!';
            return message["id"] != "a2!";
        });
        QCOMPARE(shown(merge), QStringList({"a3!", "a1!"}));
    }

    void anAccountThatCannotAnswerHoldsUpNothing()
    {
        Merge merge({"a", "b"});
        merge.needed();
        merge.took("a", {message("a", "a1", 10)}, false);
        merge.gaveUp("b");
        QCOMPARE(shown(merge), QStringList{"a1"});
        QVERIFY(merge.isOver());
        // Without accounts there is nothing to wait for.
        QVERIFY(Merge().isOver());
    }

    void everyAccountIsAskedForMessages()
    {
        Stage stage({"search"});
        Everywhere found(&stage.link, &stage.accounts, &stage.chats);
        QStringList toasts;
        connect(&found, &Everywhere::toast, this, [&toasts](const QString &text) { toasts.append(text); });
        const auto account = [](const char *id, const char *protocol) { return QJsonObject{{"id", id}, {"protocol", protocol}}; };
        stage.accounts.replace({account("a", "whatsapp"), account("b", "telegram"), account("c", "matrix")});
        const auto known = [](const char *account, const char *id, const char *name, const char *kind, bool archived = false) {
            return QJsonObject{{"account", account}, {"id", id}, {"name", name}, {"kind", kind}, {"archived", archived}};
        };
        stage.chats.replace({known("a", "c", "Family", "group"), known("b", "c", "Ana", "direct", true)});
        stage.peer.answer = [&](const QString &, const QJsonObject &request) {
            if (request["account"] == "a")
                return page({message("a", "a2", 20, "the <sea> is calm"), message("a", "lost", 15, "sea", "gone"), message("a", "a1", 10)});
            if (request["account"] == "b") {
                QJsonObject own = message("b", "b2", 18);
                own["outgoing"] = true;
                return page({own, message("b", "b1", 5)});
            }
            return QJsonObject{{"reply", "error"}, {"message", "no connection"}};
        };
        QVERIFY(!found.looking());
        stage.chats.setQuery(" se");
        stage.chats.setQuery(" sea ");
        QVERIFY(found.looking());
        QTRY_VERIFY(!found.looking());
        // Once, for the last word written, and not for one chat.
        const QList<QJsonObject> asked = stage.peer.asked("search_messages");
        QCOMPARE(asked.size(), 3);
        QCOMPARE(asked.first(), QJsonObject({{"method", "search_messages"}, {"account", "a"}, {"chat", QJsonValue::Null}, {"query", "sea"}, {"before", QJsonValue::Null},
            {"before_id", QJsonValue::Null}, {"limit", 30}}));
        // Of a chat that is not known there is nothing to open.
        QCOMPARE(roles(found, Everywhere::MessageRole), QStringList({"a2", "b2", "a1", "b1"}));
        QCOMPARE(roles(found, Everywhere::NameRole), QStringList({"Family", "Ana", "Family", "Ana"}));
        // In a direct chat only the user's own are told apart.
        QCOMPARE(roles(found, Everywhere::SenderRole), QStringList({"Carlos", text("You"), "Carlos", ""}));
        QCOMPARE(roles(found, Everywhere::ArchivedRole), QStringList({"false", "true", "false", "true"}));
        QCOMPARE(roles(found, Everywhere::TextRole).first(), "the &lt;<b>sea</b>&gt; is calm");
        QCOMPARE(roles(found, Everywhere::NetworkColorRole).first(), roles(found, Everywhere::NetworkColorRole).at(2));
        QCOMPARE(toasts, QStringList{text("Could not search") + ": " + text("no connection")});

        // What was found stays until there is something else.
        stage.chats.setQuery("seal");
        QCOMPARE(found.count(), 4);
        QVERIFY(found.looking());
        stage.peer.answer = [](const QString &, const QJsonObject &) { return page({}); };
        QTRY_COMPARE(found.count(), 0);
        QVERIFY(!found.looking());
        // Without anything to look for nobody is asked.
        stage.peer.forget();
        stage.chats.setQuery("  ");
        QTest::qWait(50);
        QVERIFY(!found.looking() && stage.peer.asked("search_messages").isEmpty());
    }

    void moreComesWhenTheEndIsNear()
    {
        Stage stage({"search"});
        Everywhere found(&stage.link, &stage.accounts, &stage.chats);
        stage.accounts.replace({QJsonObject{{"id", "a"}, {"protocol", "whatsapp"}}});
        stage.chats.replace({QJsonObject{{"account", "a"}, {"id", "c"}, {"name", "Ana"}, {"kind", "direct"}}});
        stage.peer.answer = [](const QString &, const QJsonObject &request) {
            QJsonArray messages;
            const int from = request["before"].isNull() ? 100 : request["before"].toInt();
            for (int i = 1; i <= 30; ++i)
                messages.append(message("a", qPrintable(QString::number(from - i)), from - i));
            return page(messages, from == 100);
        };
        stage.chats.setQuery("sea");
        QTRY_COMPARE(found.count(), 30);
        QTest::qWait(30);
        QCOMPARE(stage.peer.asked("search_messages").size(), 1);
        found.more();
        QTRY_COMPARE(found.count(), 60);
        QCOMPARE(stage.peer.asked("search_messages").last()["before_id"].toString(), "70");
        QVERIFY(!found.looking());
        found.more();
        QTest::qWait(30);
        QCOMPARE(stage.peer.asked("search_messages").size(), 2);

        // What is deleted goes from it, and so does a chat with all of its own.
        stage.peer.say({{"event", "message_removed"}, {"account", "a"}, {"chat", "c"}, {"message", "99"}});
        QTRY_COMPARE(found.count(), 59);
        QJsonObject deleted = message("a", "98", 98);
        deleted["content"] = QJsonObject{{"type", "deleted"}};
        stage.peer.say({{"event", "messages"}, {"account", "a"}, {"chat", "c"}, {"messages", QJsonArray{deleted}}});
        QTRY_COMPARE(found.count(), 58);
        // One that was changed says so, while it still has what was looked for.
        stage.peer.say({{"event", "messages"}, {"account", "a"}, {"chat", "c"}, {"messages", QJsonArray{message("a", "97", 97, "the Sea"), message("a", "96", 96, "land")}}});
        QTRY_COMPARE(found.count(), 57);
        QCOMPARE(roles(found, Everywhere::TextRole).first(), "the <b>Sea</b>");
        QCOMPARE(roles(found, Everywhere::MessageRole).mid(0, 2), QStringList({"97", "95"}));
        stage.peer.say({{"event", "chat_removed"}, {"account", "a"}, {"chat", "c"}});
        QTRY_COMPARE(found.count(), 0);
    }

    // It is looked for once more, and what was found stays until then.
    void whatWasFoundInARenamedChatIsThere()
    {
        Stage stage({"search"});
        Everywhere found(&stage.link, &stage.accounts, &stage.chats);
        stage.accounts.replace({QJsonObject{{"id", "a"}, {"protocol", "whatsapp"}}});
        const QJsonObject chat{{"account", "a"}, {"id", "c"}, {"name", "Ana"}, {"kind", "direct"}};
        stage.chats.replace({chat});
        QJsonObject one = message("a", "1", 10);
        stage.peer.answer = [&one](const QString &, const QJsonObject &) { return page({one}); };
        stage.chats.setQuery("sea");
        QTRY_COMPARE(found.count(), 1);
        QSignalSpy went(&found, &Everywhere::rowsRemoved);
        QJsonObject now = chat;
        now["id"] = "d";
        now["name"] = "Otto";
        one["chat"] = "d";
        one["id"] = "g1";
        stage.peer.say({{"event", "chat_renamed"}, {"account", "a"}, {"old", "c"}, {"chat", now}});
        stage.peer.say({{"event", "chat_removed"}, {"account", "a"}, {"chat", "c"}});
        QTRY_COMPARE(roles(found, Everywhere::MessageRole), QStringList{"g1"});
        QCOMPARE(roles(found, Everywhere::ChatRole), QStringList{"d"});
        QCOMPARE(roles(found, Everywhere::NameRole), QStringList{"Otto"});
        QCOMPARE(went.size(), 0);
        QCOMPARE(stage.peer.asked("search_messages").size(), 2);
    }

    // Others take the place of those that go, or there would be no whole page
    // to go on from.
    void aPageStaysWhole()
    {
        Stage stage({"search"});
        Everywhere found(&stage.link, &stage.accounts, &stage.chats);
        stage.accounts.replace({QJsonObject{{"id", "a"}, {"protocol", "whatsapp"}}, QJsonObject{{"id", "b"}, {"protocol", "whatsapp"}}});
        const auto known = [](const char *account) { return QJsonObject{{"account", account}, {"id", "c"}, {"name", "Ana"}, {"kind", "direct"}}; };
        stage.chats.replace({known("a"), known("b")});
        stage.peer.answer = [](const QString &, const QJsonObject &request) {
            const QByteArray account = request["account"].toString().toLatin1();
            QJsonArray messages;
            for (int i = 0; i < 20; ++i)
                messages.append(message(account, qPrintable(account + QString::number(i)), 100 - i));
            return page(messages);
        };
        stage.chats.setQuery("sea");
        QTRY_COMPARE(found.count(), 30);
        // The one that waits is changed too.
        stage.peer.say({{"event", "messages"}, {"account", "b"}, {"chat", "c"}, {"messages", QJsonArray{message("b", "b15", 85, "no sea")}}});
        stage.peer.say({{"event", "message_removed"}, {"account", "a"}, {"chat", "c"}, {"message", "a0"}});
        QTRY_COMPARE(roles(found, Everywhere::MessageRole).first(), "b0");
        QCOMPARE(found.count(), 30);
        stage.peer.say({{"event", "message_removed"}, {"account", "a"}, {"chat", "c"}, {"message", "a1"}});
        QTRY_COMPARE(roles(found, Everywhere::MessageRole).last(), "b15");
        QCOMPARE(roles(found, Everywhere::TextRole).last(), "no <b>sea</b>");
        found.more();
        QTRY_COMPARE(found.count(), 38);
        QVERIFY(!found.looking());
    }

    // An older daemon finds chats and no messages.
    void withoutTheServiceThereAreOnlyChats()
    {
        Stage stage({});
        Everywhere found(&stage.link, &stage.accounts, &stage.chats);
        stage.accounts.replace({QJsonObject{{"id", "a"}, {"protocol", "whatsapp"}}});
        stage.chats.setQuery("sea");
        QTRY_VERIFY(!found.looking());
        QVERIFY(stage.peer.asked("search_messages").isEmpty());
    }
};

CONFLUENCE_TEST(SearchTest, "search")
#include "search.moc"
