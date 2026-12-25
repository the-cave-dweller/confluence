// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#pragma once
#include <QJsonObject>
#include <QString>

// The last message of a chat, as its row in the list shows it.
struct Preview {
    // Who wrote it, where several do; empty elsewhere.
    QString sender;
    // The icon that stands for the sign the daemon puts in front of what is no
    // text.
    QString icon;
    QString text;
    bool deleted = false, call = false;

    bool operator==(const Preview &) const = default;

    static Preview of(const QJsonObject &chat);
    // All of it in one line of text.
    QString line() const { return sender.isEmpty() ? text : sender + QStringLiteral(": ") + text; }
};

namespace chatline {

// How far the last message got, by its name in the protocol, when it is one of
// the user's own; empty otherwise.
QString delivery(const QJsonObject &chat, const Preview &preview);

// How large a row is.
struct Measure {
    int avatar, height;
    bool operator==(const Measure &) const = default;
};
// A phone has larger rows, for the thumb, and a list may be made compact.
Measure measure(bool narrow, bool compact);

// A number of unread messages in the little room there is for it.
QString countText(int count);

} // namespace chatline
