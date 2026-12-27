// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#include "Tabs.h"

#include "Networks.h"
#include "Tests.h"
#include "Texts.h"

// Which chats the list shows, and what there is to choose from. The cases are
// those of the GTK interface, by the same names.
class TabsTest : public QObject
{
    Q_OBJECT
    static QJsonObject with(QJsonObject one, const char *key, const QJsonValue &value)
    {
        one[QLatin1String(key)] = value;
        return one;
    }
    static QJsonObject account(const char *id, const char *protocol, const char *state = "online")
    {
        return {{"id", id}, {"protocol", protocol}, {"label", QString::fromLatin1(id) + "@example"}, {"state", QJsonObject{{"state", state}}}};
    }
    static QJsonObject chat(const char *account, const char *id, const char *network = nullptr)
    {
        return {{"account", account}, {"id", id}, {"kind", "direct"}, {"network", network ? QJsonValue(network) : QJsonValue()}};
    }
    static QJsonObject unread(const QJsonObject &chat) { return with(chat, "unread", 2); }
    static QJsonObject group(const QJsonObject &chat) { return with(chat, "kind", "group"); }

    // Two accounts: a WhatsApp one, and one with chats of several networks.
    static QJsonArray linked() { return {account("wa", "whatsapp"), account("mx", "matrix")}; }
    static QList<QJsonObject> chats()
    {
        return {chat("mx", "room"), unread(chat("mx", "noor", "signal")), unread(group(chat("mx", "bridged", "carrier-pigeon"))), unread(group(chat("mx", "climbing", "whatsapp"))),
            unread(chat("wa", "ana")), with(unread(group(chat("wa", "loud"))), "muted", true), with(chat("wa", "later"), "marked_unread", true),
            with(unread(chat("mx", "old", "telegram")), "archived", true)};
    }
    static QString networkOf(const QJsonObject &chat, const QJsonArray &accounts = linked())
    {
        for (const QJsonValue &account : accounts)
            if (account["id"] == chat["account"])
                return networks::of(account["protocol"].toString(), chat);
        return {};
    }
    static QStringList names(const Overview &overview)
    {
        QStringList out;
        for (const Overview::Tab &tab : overview.tabs)
            out.append(tab.network);
        return out;
    }
    static QStringList shown(const Choice &choice)
    {
        QStringList out;
        for (const QJsonObject &chat : chats())
            if (choice.shows(chat, networkOf(chat), false))
                out.append(chat["id"].toString());
        return out;
    }
    static Choice at(const char *tab, bool unread = false, bool groups = false, const char *account = "") { return {tab, unread, groups, account}; }

private Q_SLOTS:
    void theArchiveFollowsTheTabAndNotTheToggles()
    {
        QList<QJsonObject> chats = this->chats();
        const auto archived = [](const QJsonObject &chat) { return with(chat, "archived", true); };
        chats.append(archived(with(unread(chat("wa", "put away", "")), "muted", true)));
        chats.append(archived(with(chat("mx", "marked", "whatsapp"), "marked_unread", true)));
        chats.append(archived(chat("mx", "read", "whatsapp")));
        const auto of = [&chats](const Choice &choice) {
            QStringList ids;
            for (const QJsonObject &chat : chats)
                if (choice.archives(chat, networkOf(chat)))
                    ids.append(chat["id"].toString());
            return ids;
        };
        QCOMPARE(of({}), QStringList({"old", "put away", "marked", "read"}));
        QCOMPARE(of(at("whatsapp")), QStringList({"put away", "marked", "read"}));
        QCOMPARE(of(at("signal")), QStringList());
        QCOMPARE(of(at("whatsapp", true, true, "mx")), QStringList({"marked", "read"}));
        // Muted and marked ones count too, each once.
        const auto count = [&chats](const Choice &choice) { return choice.archived(chats, [](const QJsonObject &chat) { return networkOf(chat); }); };
        QCOMPARE(count({}), (Archived{4, 3}));
        QCOMPARE(count(at("whatsapp")), (Archived{3, 2}));
        QCOMPARE(count(at("signal")), Archived());
        QCOMPARE(count(at("whatsapp", true, true, "mx")), (Archived{2, 1}));
    }

    void thereIsATabForEachNetworkWithChats()
    {
        const Overview overview = Overview::of(linked(), chats());
        // In the order of the table, one it does not have at the end, and none
        // for a network with nothing but archived chats.
        QCOMPARE(names(overview), QStringList({"whatsapp", "matrix", "signal", "carrier-pigeon"}));
        QVERIFY(overview.hasTabs() && overview.hasToggles());
        // The accounts in the order linked, whichever chat came first.
        QCOMPARE(overview.sharing("whatsapp"), QStringList({"wa", "mx"}));
        QVERIFY(overview.sharing("signal").isEmpty() && overview.sharing("").isEmpty());
    }

    void aTabCountsItsUnreadChatsThatAreNotMuted()
    {
        const Overview overview = Overview::of(linked(), chats());
        QList<int> counts;
        for (const Overview::Tab &tab : overview.tabs)
            counts.append(tab.unread);
        // One marked by hand counts too, and an archived one does not.
        QCOMPARE(counts, QList<int>({3, 0, 1, 1}));
        QCOMPARE(overview.unread, 5);
    }

    void aChatOfAnAccountNotKnownYetHasNoTab()
    {
        const Overview overview = Overview::of({account("mx", "matrix")}, {unread(chat("wa", "ana")), chat("mx", "room")});
        QCOMPARE(names(overview), QStringList{"matrix"});
        QCOMPARE(overview.unread, 1);
        QVERIFY(Choice().shows(chat("wa", "ana"), {}, false));
        QVERIFY(!at("whatsapp").shows(chat("wa", "ana"), {}, false));
    }

    void theTabAndTheTogglesWorkTogether()
    {
        QCOMPARE(shown({}).size(), 7);
        QCOMPARE(shown(at("whatsapp")), QStringList({"climbing", "ana", "loud", "later"}));
        // Muted chats are unread as well.
        QCOMPARE(shown(at("whatsapp", true)), QStringList({"climbing", "ana", "loud", "later"}));
        QCOMPARE(shown(at("whatsapp", true, true)), QStringList({"climbing", "loud"}));
        QCOMPARE(shown(at("whatsapp", true, true, "wa")), QStringList{"loud"});
        QCOMPARE(shown(at("matrix", true)), QStringList());
        QCOMPARE(shown(at("", false, true)), QStringList({"bridged", "climbing", "loud"}));
        QCOMPARE(shown(at("", true)).size(), 6);
        // An archived chat is in no tab.
        QCOMPARE(shown(at("telegram")), QStringList());
    }

    void aChannelIsNoGroup()
    {
        QVERIFY(!at("", false, true).shows(with(chat("wa", "news"), "kind", "channel"), "whatsapp", false));
    }

    void aChatThatWasOpenedStaysWhenItIsRead()
    {
        const Choice unread = at("whatsapp", true);
        const QJsonObject read = chat("wa", "ana");
        QVERIFY(!unread.shows(read, "whatsapp", false));
        QVERIFY(unread.shows(read, "whatsapp", true));
        // Being told of it once more changes nothing.
        QCOMPARE(unread.revealing(read, "whatsapp", true), unread);
        QCOMPARE(unread.revealing(read, "whatsapp", false), at("whatsapp"));
        // That is all it is kept for.
        QVERIFY(!unread.shows(read, "signal", true));
        QVERIFY(!at("whatsapp", true, true).shows(read, "whatsapp", true));
        QVERIFY(!at("whatsapp", true, false, "mx").shows(read, "whatsapp", true));
        QVERIFY(!unread.shows(with(read, "archived", true), "whatsapp", true));
    }

    void whatIsRememberedIsWhatChanged()
    {
        const Choice choice = Choice::remembered({{"tab", "signal"}, {"unread_only", true}, {"groups_only", false}});
        QCOMPARE(choice, at("signal", true));
        QCOMPARE(Choice::remembered({{"tab", "all"}}), Choice());
        QCOMPARE(Choice::remembered({}), Choice());
        QCOMPARE(choice.changes(choice, choice), QJsonObject());
        QCOMPARE(at("", true).changes(choice, choice), QJsonObject({{"tab", "all"}}));
        QCOMPARE(at("signal", false, true).changes(choice, choice), QJsonObject({{"unread_only", false}, {"groups_only", true}}));
        QCOMPARE(at("signal", true, false, "mx").changes(choice, choice), QJsonObject());
    }

    void whatIsRememberedWasOnScreen()
    {
        // A chat of another tab was opened, and the list went to the tab with
        // everything. Then the user turned a toggle on.
        const Choice kept = at("telegram"), moved, groups = at("", false, true);
        QCOMPARE(groups.changes(moved, kept), QJsonObject({{"tab", "all"}, {"groups_only", true}}));
        // The tab where the list went to, chosen by the user as well.
        QCOMPARE(moved.changes(moved, kept), QJsonObject({{"tab", "all"}}));
        // Back to the one that is kept: said all the same, since what is held
        // to be kept may be behind.
        QCOMPARE(kept.changes(moved, kept), QJsonObject({{"tab", "telegram"}}));
        // Nobody knows yet what is kept.
        QCOMPARE(groups.changes(moved, std::nullopt), QJsonObject({{"tab", "all"}, {"unread_only", false}, {"groups_only", true}}));
    }

    void aRememberedTabThatIsNotThereIsTheOneWithEverything()
    {
        const Overview overview = Overview::of(linked(), chats());
        QCOMPARE(overview.settle(at("signal")), at("signal"));
        for (const char *gone : {"telegram", "slack"})
            QCOMPARE(overview.settle(at(gone, true)), at("", true));
        // The last chat of the tab went.
        QList<QJsonObject> fewer = chats();
        fewer.removeIf([](const QJsonObject &chat) { return chat["id"].toString() == QLatin1String("noor"); });
        QCOMPARE(Overview::of(linked(), fewer).settle(at("signal")), Choice());
        // An account that does not share the tab narrows nothing down.
        QCOMPARE(overview.settle(at("whatsapp", false, false, "wa")), at("whatsapp", false, false, "wa"));
        QCOMPARE(overview.settle(at("whatsapp", false, false, "gone")), at("whatsapp"));
        QCOMPARE(overview.settle(at("signal", false, false, "mx")), at("signal"));
    }

    void withOneNetworkThereIsNothingToChoose()
    {
        const auto of = [](int count) {
            QList<QJsonObject> chats;
            for (int i = 0; i < count; ++i)
                chats.append(chat("wa", QByteArray::number(i).constData()));
            return Overview::of(linked(), chats);
        };
        const Overview few = of(14), many = of(15);
        QVERIFY(!few.hasTabs() && !few.hasToggles());
        // Nothing stays hidden by what cannot be seen.
        QCOMPARE(few.settle(at("whatsapp", true, true)), Choice());
        QVERIFY(!many.hasTabs() && many.hasToggles());
        QCOMPARE(many.settle(at("whatsapp", true)), at("", true));
        QVERIFY(!many.marks({}, false) && !many.marks({}, true));
    }

    void aChatOpenedFromOutsideShowsInTheList()
    {
        const auto open = [](const Choice &choice, const char *id) {
            for (const QJsonObject &chat : chats())
                if (chat["id"].toString() == QLatin1String(id)) {
                    const Choice after = choice.revealing(chat, networkOf(chat), false);
                    if (!chat["archived"].toBool() && !after.shows(chat, networkOf(chat), false))
                        qFatal("%s is not shown", id);
                    return after;
                }
            qFatal("no %s", id);
        };
        // The tab has it: nothing changes.
        QCOMPARE(open(at("signal"), "noor"), at("signal"));
        QCOMPARE(open(at("signal"), "ana"), Choice());
        // Only what hides it goes.
        const Choice toggled = at("signal", true, true);
        QCOMPARE(open(toggled, "climbing"), at("", true, true));
        QCOMPARE(open(toggled, "room"), Choice());
        QCOMPARE(open(toggled, "noor"), at("signal", true));
        const Choice narrowed = at("whatsapp", false, false, "mx");
        QCOMPARE(open(narrowed, "climbing"), narrowed);
        QCOMPARE(open(narrowed, "ana"), at("whatsapp"));
        // No tab has an archived one.
        QCOMPARE(open(toggled, "old"), toggled);
    }

    void chatsAreMarkedWhereNetworksMix()
    {
        const Overview overview = Overview::of(linked(), chats());
        QVERIFY(overview.marks({}, false));
        QVERIFY(!overview.marks(at("signal"), false));
        QVERIFY(overview.marks(at("signal"), true));
        // Two accounts share this one.
        QVERIFY(overview.marks(at("whatsapp"), false));
        // The other network has archived chats only, which a search finds.
        const Overview mixed = Overview::of(linked(), {chat("wa", "ana"), with(chat("mx", "old"), "archived", true)});
        QVERIFY(!mixed.marks({}, false) && mixed.marks({}, true));
    }

    void aBridgedChatIsNotOfItsAccountsOwnNetwork()
    {
        QCOMPARE(networkOf(chat("mx", "a", "whatsappgo")), "whatsapp");
        QCOMPARE(networkOf(chat("mx", "a", "mautrix-whatsapp")), "whatsapp");
        QVERIFY(networks::isBridged("matrix", chat("mx", "a", "signal")));
        QVERIFY(!networks::isBridged("matrix", chat("mx", "a")));
        // Whatever the chat says, that is what the account is.
        QVERIFY(!networks::isBridged("whatsapp", chat("wa", "a", "signal")));
        QVERIFY(!networks::isBridged("", chat("gone", "a", "signal")));
    }

    void theTabsFollowOneAnother()
    {
        const Overview overview = Overview::of(linked(), chats());
        QCOMPARE(overview.at(0), std::optional(QString()));
        QCOMPARE(overview.at(1), std::optional(QString("whatsapp")));
        QCOMPARE(overview.at(4), std::optional(QString("carrier-pigeon")));
        QCOMPARE(overview.at(5), std::nullopt);
        QCOMPARE(overview.beside("", true), "whatsapp");
        QCOMPARE(overview.beside("whatsapp", true), "matrix");
        QCOMPARE(overview.beside("carrier-pigeon", true), "");
        QCOMPARE(overview.beside("", false), "carrier-pigeon");
        QCOMPARE(overview.beside("whatsapp", false), "");
        QCOMPARE(Overview().beside("", true), "");
    }

    void theHeaderTellsWhatIsOffline()
    {
        const auto told = [](const QJsonArray &accounts) {
            const Trouble trouble = Trouble::of(accounts);
            return trouble.names.isEmpty() ? trouble.state : trouble.names + ": " + trouble.state;
        };
        const auto off = [](const char *names) { return QString::fromUtf8(names) + ": " + text("offline"); };
        QCOMPARE(told({}), "");
        QCOMPARE(told(linked()), "");
        const QJsonObject offline = account("wa", "whatsapp", "offline"), connecting = account("tg", "telegram", "connecting"), matrix = account("mx", "matrix");
        QCOMPARE(told({offline}), text("Offline"));
        QCOMPARE(told({connecting}), text("Connecting…"));
        QCOMPARE(told({offline, connecting}), text("Connecting…"));
        QCOMPARE(told({matrix, connecting}), "");
        QCOMPARE(told({matrix, offline}), off("WhatsApp"));
        QCOMPARE(told({matrix, offline, account("wa2", "whatsapp")}), off("WhatsApp (wa@example)"));

        // The bridges of an account, by its name, which is said once.
        const auto bridge = [](const char *network, bool connected) { return QJsonObject{{"network", network}, {"connected", connected}}; };
        const QJsonObject beeper = with(with(matrix, "label", "@me:beeper.com"), "bridges",
            QJsonArray{bridge("telegram", true), bridge("whatsapp", false), bridge("discord", false), bridge("whatsapp", false)});
        QCOMPARE(told({beeper}), off("WhatsApp, Discord (Beeper)"));
        // What is not of that account stands apart.
        QCOMPARE(told({account("tg", "telegram", "offline"), beeper}), off("Telegram · WhatsApp, Discord (Beeper)"));
        // One that is offline itself knows nothing of them.
        QCOMPARE(told({with(beeper, "state", QJsonObject{{"state", "offline"}}), account("tg", "telegram")}), off("Beeper"));
    }

    void anEmptyListSaysWhatWasLookedFor()
    {
        QCOMPARE(at("whatsapp", true).nothing(), textWith("No unread chats in {}", "WhatsApp"));
        QCOMPARE(at("", true).nothing(), text("No unread chats"));
        QCOMPARE(at("whatsapp", true, true).nothing(), textWith("No unread groups in {}", "WhatsApp"));
        QCOMPARE(at("", true, true).nothing(), text("No unread groups"));
        QCOMPARE(at("whatsapp", false, true).nothing(), textWith("No groups in {}", "WhatsApp"));
        QCOMPARE(at("", false, true).nothing(), text("No groups"));
    }
};

CONFLUENCE_TEST(TabsTest, "tabs")
#include "tabs.moc"
