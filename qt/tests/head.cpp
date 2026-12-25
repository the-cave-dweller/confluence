// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#include "Head.h"

#include "ChatList.h"
#include "Tests.h"
#include "Texts.h"

using head::Status;
using head::Tone;

// What the line under the name of a conversation says. The cases are those of
// the GTK interface, by the same names.
class HeadTest : public QObject
{
    Q_OBJECT

    static QJsonObject account(const char *id, const char *protocol, const char *state = "online", const char *label = nullptr)
    {
        return {{"id", id}, {"protocol", protocol}, {"label", label ? QString::fromLatin1(label) : QString::fromLatin1(id) + "@example"}, {"state", QJsonObject{{"state", state}}}};
    }
    static QJsonObject chat(const char *kind, const char *network = nullptr)
    {
        return {{"account", "a"}, {"id", "c"}, {"kind", kind}, {"network", network ? QJsonValue(network) : QJsonValue()}};
    }

private Q_SLOTS:
    void whoWritesGoesBeforeTheTroubleAndThatBeforeTheNetwork()
    {
        const auto one = [](const char *state) { return QJsonArray{account("a", "matrix", state)}; };
        const QJsonObject direct = chat("direct"), online{{"online", true}};
        const Status typing{"typing…", Tone::Lively}, offline{text("Offline"), Tone::Trouble};
        QCOMPARE(head::status("typing…", direct, one("online"), online), typing);
        QCOMPARE(head::status("typing…", direct, one("offline"), online), typing);
        for (const char *state : {"offline", "connecting", "needs_login", "error"})
            QCOMPARE(head::status({}, direct, one(state), online), offline);
        const Status there{text("online") + " · Matrix", Tone::Plain};
        QCOMPARE(head::status({}, direct, one("online"), online), there);
        QCOMPARE(head::status({}, direct, one("online")), Status({"Matrix", Tone::Plain}));
        // Before the accounts are known there is nothing to say.
        QCOMPARE(head::status({}, direct, {}), Status());
        QCOMPARE(offline.name(), "trouble");
        QCOMPARE(typing.name(), "lively");
        QCOMPARE(there.name(), "plain");
    }

    void aChatSaysThroughWhichAccountItComes()
    {
        const QJsonObject beeper = account("a", "matrix", "online", "@a:beeper.com");
        const QJsonObject whatsapp = chat("direct", "whatsapp"), own = chat("direct");
        const auto line = [](const QJsonObject &chat, const QJsonArray &accounts) { return head::status({}, chat, accounts).text; };
        const QString bridged = "WhatsApp · " + textWith("via {}", text("Beeper"));
        QCOMPARE(line(whatsapp, {beeper}), bridged);
        // An account of another network changes nothing, one of the same does.
        QCOMPARE(line(own, {account("a", "matrix"), account("b", "whatsapp")}), "Matrix");
        QCOMPARE(line(own, {account("a", "matrix"), account("b", "matrix")}), "Matrix · a@example");

        // The account is connected, and its bridge to that network is not.
        const auto with = [&](bool connected) {
            QJsonObject out = beeper;
            out["bridges"] = QJsonArray{QJsonObject{{"network", "whatsapp"}, {"connected", connected}}};
            return QJsonArray{out};
        };
        QCOMPARE(line(whatsapp, with(true)), bridged);
        QCOMPARE(line(whatsapp, with(false)), text("Offline"));
        QCOMPARE(line(own, with(false)), "Matrix");
    }

    void whereThereIsRoomTheAccountIsAlwaysTold()
    {
        const QJsonObject own = chat("direct");
        using head::Connection;
        QCOMPARE(head::connection(own, {account("a", "matrix")}), Connection({"matrix", "Matrix · a@example"}));
        QCOMPARE(head::connection(own, {account("a", "matrix"), account("b", "matrix")}), Connection({"matrix", "Matrix · a@example"}));
        const QString bridged = "WhatsApp · " + textWith("via {}", text("Beeper"));
        QCOMPARE(head::connection(chat("direct", "whatsapp"), {account("a", "matrix", "online", "@a:beeper.com")}), Connection({"whatsapp", bridged}));
        QCOMPARE(head::connection(own, {}), Connection());
    }

    void aGroupSaysHowManyTheyAreAndAPersonWhenTheyWereThere()
    {
        const QJsonObject group = chat("group"), direct = chat("direct");
        const auto of = [&](const QJsonValue &count) { return head::presence(group, {{"member_count", count}, {"online", true}}); };
        QCOMPARE(of(4), textWith("{} members", "4"));
        QCOMPARE(of(1), text("1 member"));
        QCOMPARE(of(0), QString());
        QCOMPARE(of({}), QString());
        const auto seen = [&](const QJsonValue &online, const QJsonValue &last) { return head::presence(direct, {{"online", online}, {"last_seen", last}}); };
        QCOMPARE(seen(true, 5000), text("online"));
        QCOMPARE(seen(false, 5000), textWith("last seen {}", ChatList::listTime(5000)));
        QCOMPARE(seen(false, {}), QString());
        QCOMPARE(seen({}, {}), QString());
    }
};

CONFLUENCE_TEST(HeadTest, "head")
#include "head.moc"
