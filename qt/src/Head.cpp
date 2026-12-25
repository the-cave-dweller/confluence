// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#include "Head.h"

#include "ChatList.h"
#include "Networks.h"
#include "Rights.h"
#include "Texts.h"

#include <algorithm>

namespace {

// The account of a chat, among those the daemon gives.
QJsonObject accountOf(const QJsonObject &chat, const QJsonArray &accounts)
{
    const auto at = std::find_if(accounts.begin(), accounts.end(), [&](const QJsonValue &one) { return one["id"] == chat["account"]; });
    return at == accounts.end() ? QJsonObject() : at->toObject();
}

// Whether nothing goes in or out of a chat: its account is not connected, or
// what connects that account to the network of the chat is not.
bool isOffline(const QJsonObject &chat, const QJsonObject &account, const QString &network)
{
    if (account["state"]["state"].toString() != QLatin1String("online"))
        return true;
    if (chat["network"].toString().isEmpty())
        return false;
    const QJsonArray bridges = account["bridges"].toArray();
    return std::any_of(bridges.begin(), bridges.end(),
        [&](const QJsonValue &bridge) { return networks::normalize(bridge["network"].toString()) == network && !bridge["connected"].toBool(); });
}

// The network of a chat, and through which account it comes where that is not
// plain to see.
QString through(const QJsonObject &chat, const QJsonObject &account, const QJsonArray &accounts, const QString &network)
{
    const QString protocol = account["protocol"].toString(), name = networks::displayName(network), label = networks::shortLabel(account, accounts);
    const QString both = QStringLiteral("%1 · %2");
    if (networks::isBridged(protocol, chat))
        return both.arg(name, textWith("via {}", label));
    const auto alike = std::count_if(accounts.begin(), accounts.end(), [&](const QJsonValue &other) { return other["protocol"].toString() == protocol; });
    return alike > 1 ? both.arg(name, label) : name;
}

} // namespace

QString head::Status::name() const
{
    return tone == Tone::Lively ? QStringLiteral("lively") : tone == Tone::Trouble ? QStringLiteral("trouble") : QStringLiteral("plain");
}

QString head::presence(const QJsonObject &chat, const QJsonObject &details)
{
    if (!rights::isDirect(chat)) {
        const qint64 count = details["member_count"].toInteger();
        return count > 0 ? textCount("1 member", "{} members", count) : QString();
    }
    if (details["online"].toBool())
        return text("online");
    const qint64 seen = details["last_seen"].toInteger();
    return seen > 0 ? textWith("last seen {}", ChatList::listTime(seen)) : QString();
}

head::Status head::status(const QString &activity, const QJsonObject &chat, const QJsonArray &accounts, const QJsonObject &details)
{
    if (!activity.isEmpty())
        return {activity, Tone::Lively};
    const QJsonObject account = accountOf(chat, accounts);
    const QString network = networks::of(account["protocol"].toString(), chat);
    // Before the accounts are known there is nothing to say.
    if (network.isEmpty())
        return {};
    if (isOffline(chat, account, network))
        return {text("Offline"), Tone::Trouble};
    // The end of the line may have no room.
    const QString there = presence(chat, details), where = through(chat, account, accounts, network);
    return {there.isEmpty() ? where : QStringLiteral("%1 · %2").arg(there, where), Tone::Plain};
}

head::Connection head::connection(const QJsonObject &chat, const QJsonArray &accounts)
{
    const QJsonObject account = accountOf(chat, accounts);
    const QString network = networks::of(account["protocol"].toString(), chat);
    if (network.isEmpty())
        return {};
    const QString name = networks::displayName(network), told = through(chat, account, accounts, network);
    return {network, told == name ? QStringLiteral("%1 · %2").arg(name, networks::shortLabel(account, accounts)) : told};
}
