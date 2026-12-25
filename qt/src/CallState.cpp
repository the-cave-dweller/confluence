// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#include "CallState.h"

#include "Media.h"
#include "Texts.h"

#include <algorithm>

namespace calls {

static QString stateOf(const QJsonObject &call)
{
    return call["state"]["state"].toString();
}

// In the words of the daemon.
static QString reasonOf(const QJsonObject &call)
{
    const QString reason = call["ended"].toString();
    return reason.isEmpty() ? call["state"]["reason"].toString() : reason;
}

End endOf(const QJsonObject &call)
{
    const QString reason = reasonOf(call);
    if (reason == QLatin1String("connection_lost"))
        return call["participants"].toArray().isEmpty() ? End::Stays : End::Passes;
    // It was the user who declined it, here or somewhere else.
    if (reason == QLatin1String("declined"))
        return call["outgoing"].toBool() ? End::Passes : End::Gone;
    static const QStringList said{QStringLiteral("busy"), QStringLiteral("missed"), QStringLiteral("failed"), QStringLiteral("elsewhere"), QStringLiteral("no_audio")};
    return said.contains(reason) ? End::Passes : End::Gone;
}

QString endText(const QJsonObject &call)
{
    const QString reason = reasonOf(call);
    if (reason == QLatin1String("busy"))
        return text("Busy");
    if (reason == QLatin1String("missed"))
        return call["outgoing"].toBool() ? text("No answer") : call["video"].toBool() ? text("Missed video call") : text("Missed call");
    if (reason == QLatin1String("declined"))
        return text("Declined");
    if (reason == QLatin1String("connection_lost"))
        return text("Connection lost");
    if (reason == QLatin1String("failed"))
        return text("The call failed");
    if (reason == QLatin1String("elsewhere"))
        return text("Answered on another device");
    if (reason == QLatin1String("no_audio"))
        return text("Could not use the microphone or the speaker");
    return text("Call ended");
}

QString stateText(const QJsonObject &call, qint64 now)
{
    const QString state = stateOf(call);
    if (state == QLatin1String("ringing"))
        return call["video"].toBool() ? text("Incoming video call") : text("Incoming call");
    if (state == QLatin1String("dialing"))
        return text("Calling…");
    if (state == QLatin1String("connecting"))
        return text("Connecting…");
    if (isEnded(call))
        return endText(call);
    if (call["reconnecting"].toBool())
        return text("Reconnecting…");
    const qint64 started = call["started_ts"].toInteger();
    return started > 0 ? media::clock(std::max<qint64>(0, now - started)) : QString();
}

bool mayCallAgain(const QJsonObject &call, std::optional<qint64> connecting)
{
    return call["outgoing"].toBool() && call["participants"].toArray().isEmpty() && stateOf(call) == QLatin1String("connecting") && connecting >= stuckMs;
}

bool isEnded(const QJsonObject &call)
{
    return stateOf(call) == QLatin1String("ended");
}

bool isAmong(const QString &id, const QJsonArray &calls)
{
    return std::any_of(calls.begin(), calls.end(), [&](const QJsonValue &call) { return call["id"] == id && !isEnded(call.toObject()); });
}

} // namespace calls
