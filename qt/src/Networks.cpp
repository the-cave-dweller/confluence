// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#include "Networks.h"

#include "Texts.h"

#include <QJsonObject>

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

QStringList linked(const QJsonArray &accounts)
{
    QStringList out;
    for (const QJsonValue &a : accounts)
        if (const QString protocol = a["protocol"].toString(); !out.contains(protocol))
            out.append(protocol);
    return out;
}

} // namespace networks
