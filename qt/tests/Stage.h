// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#pragma once
#include "Accounts.h"
#include "Conversation.h"
#include "Link.h"
#include "Peer.h"
#include "Transfers.h"

#include <QSignalSpy>
#include <QStringList>
#include <QTest>

// A conversation on screen, with a daemon that offers what a test says at the
// other end. What it says to the user is noted.
struct Stage {
    Peer peer;
    Link link;
    Accounts accounts{&link};
    ChatList chats{&link, &accounts};
    Transfers transfers{&link};
    Conversation chat{&link, &accounts, &chats, &transfers};
    QStringList toasts;

    explicit Stage(const QStringList &features)
    {
        peer.hello["features"] = QJsonArray::fromStringList(features);
        QObject::connect(&chat, &Conversation::toast, &chat, [this](const QString &text) { toasts.append(text); });
        QSignalSpy greeted(&link, &Link::greeted);
        link.start();
        if (!greeted.wait())
            qFatal("nobody greeted");
    }
    static QJsonObject chatOf(const QString &id) { return {{"account", "a"}, {"id", id}, {"name", id}, {"kind", "direct"}}; }
    void open(const QString &id = QStringLiteral("ana"))
    {
        chat.show(chatOf(id));
        QTRY_VERIFY(!chat.loading());
    }
};
