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
        QCOMPARE(networks::iconOf("signal"), "confluence-signal-symbolic");
        QCOMPARE(networks::iconOf("carrier-pigeon"), "confluence-chat-symbolic");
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
