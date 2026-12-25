// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#pragma once
#include <QHash>
#include <QJsonObject>
#include <QObject>
#include <QStringList>

class Link;

// What is being downloaded and sent. The daemon keeps the one queue there is;
// this is its reflection here, asked for again on every connection. A daemon
// that knows nothing of transfers is not asked.
class Transfers : public QObject
{
    Q_OBJECT
public:
    explicit Transfers(Link *link, QObject *parent = nullptr);

    // The one of a message, as the daemon tells it; empty when there is none.
    QJsonObject find(const QString &account, const QString &chat, const QString &message) const { return alive_.value({account, chat, message}); }
    // Whether one can be stopped.
    bool known() const;
    void cancel(const QString &account, const QString &chat, const QString &message);
    // A conversation has another id, by account and chat. What is sent there
    // goes on; the daemon ends the downloads, and says so.
    void renamed(const QPair<QString, QString> &old, const QPair<QString, QString> &now);

Q_SIGNALS:
    void changed(const QString &account, const QString &chat, const QString &message);
    // All of them may be others now.
    void replaced();

private:
    using Key = QStringList;
    static Key keyOf(const QJsonObject &transfer) { return {transfer["account"].toString(), transfer["chat"].toString(), transfer["message"].toString()}; }
    void take(const QJsonObject &transfer);

    Link *link_;
    QHash<Key, QJsonObject> alive_;
};
