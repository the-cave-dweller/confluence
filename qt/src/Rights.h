// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#pragma once
#include <QJsonArray>
#include <QJsonObject>
#include <QString>

// What an account, and one chat of it, let the user do.
namespace rights {

// Whether a chat allows something, by its name in the protocol. What the chat
// says goes before what its account does.
inline bool allows(const QJsonObject &account, const QJsonObject &chat, const char *what)
{
    const QJsonValue own = chat["caps"];
    return (own.isArray() ? own : account["caps"]).toArray().contains(QLatin1String(what));
}

inline bool isDirect(const QJsonObject &chat)
{
    return chat["kind"].toString(QStringLiteral("direct")) == QLatin1String("direct");
}

} // namespace rights
