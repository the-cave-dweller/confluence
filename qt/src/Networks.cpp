// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#include "Networks.h"

#include "Texts.h"

#include <QHash>

namespace {

// Those with an icon of their own.
const QStringList KNOWN{QStringLiteral("whatsapp"), QStringLiteral("telegram"), QStringLiteral("matrix"), QStringLiteral("bluesky"),
    QStringLiteral("discord"), QStringLiteral("googlechat"), QStringLiteral("gmessages"), QStringLiteral("gvoice"), QStringLiteral("groupme"),
    QStringLiteral("imessage"), QStringLiteral("instagram"), QStringLiteral("irc"), QStringLiteral("line"), QStringLiteral("linkedin"),
    QStringLiteral("facebook"), QStringLiteral("signal"), QStringLiteral("slack"), QStringLiteral("sms"), QStringLiteral("twitter"),
    QStringLiteral("zulip")};

// A bridge reports its network under a name of its own.
QString bridged(const QString &name)
{
    static const QHash<QString, QString> same{{QStringLiteral("facebookgo"), QStringLiteral("facebook")}, {QStringLiteral("instagramgo"), QStringLiteral("instagram")},
        {QStringLiteral("slackgo"), QStringLiteral("slack")}, {QStringLiteral("discordgo"), QStringLiteral("discord")},
        {QStringLiteral("imessagego"), QStringLiteral("imessage")}, {QStringLiteral("imessagecloud"), QStringLiteral("imessage")},
        {QStringLiteral("imessage-sms"), QStringLiteral("imessage")}, {QStringLiteral("imessage-ios"), QStringLiteral("imessage")},
        {QStringLiteral("imessage-nosip"), QStringLiteral("imessage")}, {QStringLiteral("imessagego-sms"), QStringLiteral("imessage")},
        {QStringLiteral("gmessages-sms"), QStringLiteral("gmessages")}, {QStringLiteral("gmessages-rcs"), QStringLiteral("gmessages")},
        {QStringLiteral("android-sms"), QStringLiteral("sms")}};
    QString id = name.trimmed().toLower();
    if (id.startsWith(QLatin1String("sh-")))
        id.remove(0, 3);
    return same.value(id, id);
}

} // namespace

namespace networks {

QString name(const QString &protocol)
{
    if (protocol == QLatin1String("matrix"))
        return text("Matrix");
    if (protocol == QLatin1String("whatsapp"))
        return text("WhatsApp");
    if (protocol == QLatin1String("telegram"))
        return text("Telegram");
    if (protocol == QLatin1String("demo"))
        return text("Demo");
    return protocol;
}

QString nameFor(const QString &protocol, const QJsonArray &accounts)
{
    if (protocol == QLatin1String("matrix"))
        for (const QJsonValue &a : accounts)
            if (a["protocol"].toString() == protocol && a["label"].toString().endsWith(QLatin1String(":beeper.com"), Qt::CaseInsensitive))
                return text("Beeper");
    return name(protocol);
}

QString icon(const QString &protocol)
{
    if (protocol == QLatin1String("demo"))
        return QStringLiteral("flask");
    return QStringLiteral("confluence-%1-symbolic").arg(protocol);
}

QString of(const QString &protocol, const QJsonObject &chat)
{
    if (protocol == QLatin1String("whatsapp") || protocol == QLatin1String("telegram"))
        return protocol;
    const QString network = bridged(chat["network"].toString());
    return network.isEmpty() ? QStringLiteral("matrix") : network;
}

QString iconOf(const QString &network)
{
    return QStringLiteral("confluence-%1-symbolic").arg(KNOWN.contains(network) ? network : QStringLiteral("chat"));
}

QStringList linked(const QJsonArray &accounts)
{
    QStringList out;
    for (const QJsonValue &a : accounts)
        if (const QString protocol = a["protocol"].toString(); !out.contains(protocol))
            out.append(protocol);
    return out;
}

} // namespace networks
