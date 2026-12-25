// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#pragma once
#include <QJsonArray>
#include <QJsonObject>
#include <QString>

// The line under the name of a conversation. It is always there, so that
// nothing moves when it says something else.
namespace head {

enum class Tone {
    Plain,
    // Somebody does something now.
    Lively,
    // Nothing goes in or out.
    Trouble,
};

struct Status {
    QString text;
    Tone tone = Tone::Plain;
    bool operator==(const Status &) const = default;
    // The tone by its name: `plain`, `lively` or `trouble`.
    QString name() const;
};

// Who is there: whether the other one is, or how many they are. Empty when the
// network does not tell. `details` is what the daemon answers to
// `chat_details`, and empty before that.
QString presence(const QJsonObject &chat, const QJsonObject &details);
// What somebody does goes before anything else, `activity` being empty when
// nobody does anything, and that nothing goes through goes before where it
// would go. `accounts` is the list the daemon gives.
Status status(const QString &activity, const QJsonObject &chat, const QJsonArray &accounts, const QJsonObject &details = {});

// The network of a chat, by its id, and what to say of it where there is room:
// its name and the account, whether that is plain to see or not. Empty while
// the account is not known.
struct Connection {
    QString network, text;
    bool operator==(const Connection &) const = default;
};
Connection connection(const QJsonObject &chat, const QJsonArray &accounts);

} // namespace head
