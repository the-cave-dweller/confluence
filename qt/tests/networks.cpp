// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#include "Networks.h"
#include "Tests.h"
#include "Texts.h"

#include <QJsonObject>

class NetworksTest : public QObject
{
    Q_OBJECT
    static QJsonObject account(const char *protocol, const char *label) { return {{"protocol", protocol}, {"label", label}}; }

private Q_SLOTS:
    void names()
    {
        QCOMPARE(networks::name("matrix"), "Matrix");
        QCOMPARE(networks::name("whatsapp"), "WhatsApp");
        QCOMPARE(networks::name("telegram"), "Telegram");
        QCOMPARE(networks::name("demo"), text("Demo"));
        // One of a newer daemon.
        QCOMPARE(networks::name("carrier-pigeon"), "carrier-pigeon");
    }

    void matrixOnBeepersServerIsBeeper()
    {
        const QJsonArray other{account("matrix", "@ana:example.org")}, beeper{account("matrix", "@ana:Beeper.com")};
        QCOMPARE(networks::nameFor("matrix", other), "Matrix");
        QCOMPARE(networks::nameFor("matrix", beeper), "Beeper");
        QCOMPARE(networks::nameFor("matrix", {account("matrix", "@ana:notbeeper.com")}), "Matrix");
        QCOMPARE(networks::nameFor("whatsapp", beeper), "WhatsApp");
    }

    void anAccountIsCalledByItsNetworkOrByItsName()
    {
        QJsonObject whatsapp = account("whatsapp", "+1 555 0142"), other = account("whatsapp", "+34 600"), beeper = account("matrix", "@ana:beeper.com");
        whatsapp["id"] = "w";
        other["id"] = "o";
        beeper["id"] = "b";
        QCOMPARE(networks::shortName(whatsapp, {whatsapp, beeper}), "WhatsApp");
        QCOMPARE(networks::shortName(beeper, {whatsapp, beeper}), "Beeper");
        // Two of the same network are told apart.
        QVERIFY(networks::shortName(whatsapp, {whatsapp, other}) != networks::shortName(other, {whatsapp, other}));
        QVERIFY(networks::isName("WhatsApp") && networks::isName("Telegram") && !networks::isName("The"));
    }

    void icons()
    {
        QCOMPARE(networks::icon("telegram"), "confluence-telegram-symbolic");
        QCOMPARE(networks::icon("demo"), "flask");
    }

    void aChatIsOnTheNetworkItComesFrom()
    {
        const auto of = [](const char *protocol, const char *network) { return networks::of(protocol, {{"network", network ? QJsonValue(network) : QJsonValue()}}); };
        for (const char *network : {"signal", "", static_cast<const char *>(nullptr)}) {
            QCOMPARE(of("whatsapp", network), "whatsapp");
            QCOMPARE(of("telegram", network), "telegram");
        }
        for (const char *protocol : {"matrix", "demo"}) {
            QCOMPARE(of(protocol, "whatsapp"), "whatsapp");
            QCOMPARE(of(protocol, " WhatsApp "), "whatsapp");
            QCOMPARE(of(protocol, "instagramgo"), "instagram");
            QCOMPARE(of(protocol, "sh-discordgo"), "discord");
            QCOMPARE(of(protocol, "Carrier-Pigeon"), "carrier-pigeon");
            QCOMPARE(of(protocol, " "), "matrix");
            QCOMPARE(of(protocol, nullptr), "matrix");
        }
        // Nothing is known of a chat before its account.
        QCOMPARE(of("", "signal"), "");
    }

    void aNetworkLooksTheSameForAnAccountAndForAChat()
    {
        for (const char *protocol : {"matrix", "whatsapp", "telegram"}) {
            const QString id = networks::of(protocol, {});
            QCOMPARE(networks::icon(protocol), networks::iconOf(id));
            QCOMPARE(networks::name(protocol), networks::displayName(id));
        }
    }

    void everyNetworkHasItsColour()
    {
        QCOMPARE(networks::displayName("facebook"), "Messenger");
        QCOMPARE(networks::iconOf("facebook"), "confluence-facebook-symbolic");
        QCOMPARE(networks::colorOf("facebook"), "#813d9c");
        QCOMPARE(networks::colorOf("whatsapp"), "#26a269");
        // Signing in to it shows the service, not what it is made of.
        QCOMPARE(networks::iconOf("beeper"), "confluence-beeper-symbolic");
        QCOMPARE(networks::colorOf("beeper"), "#9141ac");
        // One that is not in the table.
        QCOMPARE(networks::displayName("carrier-pigeon"), "Carrier-pigeon");
        QCOMPARE(networks::iconOf("carrier-pigeon"), "confluence-chat-symbolic");
        QCOMPARE(networks::colorOf("carrier-pigeon"), "#5e5c64");
        QCOMPARE(networks::displayName(""), "");
    }

    void theirTabsGoInTheOrderOfTheTable()
    {
        QStringList tabs{"zulip", "yo", "matrix", "aol", "signal", "whatsapp"};
        std::sort(tabs.begin(), tabs.end(), networks::before);
        QCOMPARE(tabs, QStringList({"whatsapp", "matrix", "signal", "zulip", "aol", "yo"}));
    }

    void anAccountOfBeeperGoesByThatName()
    {
        const QJsonObject beeper = account("matrix", "@a:Beeper.com"), other = account("matrix", "@b:example.org"), third = account("matrix", "@c:beeper.com");
        QCOMPARE(networks::accountName(beeper), text("Beeper"));
        QCOMPARE(networks::accountName(other), "Matrix");
        QCOMPARE(networks::shortLabel(beeper, {beeper, other}), text("Beeper"));
        QCOMPARE(networks::shortLabel(other, {beeper, other}), "@b:example.org");
        // With two of them the name says nothing.
        QCOMPARE(networks::shortLabel(third, {beeper, third}), "@c:beeper.com");
    }

    void linkedOnesOnceInTheOrderLinked()
    {
        const QJsonArray accounts{account("telegram", "1"), account("matrix", "2"), account("telegram", "3")};
        QCOMPARE(networks::linked(accounts), QStringList({"telegram", "matrix"}));
        QCOMPARE(networks::linked({}), QStringList());
    }
};

CONFLUENCE_TEST(NetworksTest, "networks")
#include "networks.moc"
