// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#pragma once
#include <QAbstractListModel>
#include <QHash>
#include <QJsonArray>
#include <QJsonObject>
#include <QSet>

class Accounts;
class Link;

using ChatKey = QPair<QString, QString>; // account, chat

// `Chats` in QML: pinned chats first, then the most recent. Archived ones
// only show up when searched for.
class ChatList : public QAbstractListModel
{
    Q_OBJECT
    Q_PROPERTY(QString query MEMBER query_ WRITE setQuery NOTIFY queryChanged)
    // Whether there is no chat at all, whatever the search says.
    Q_PROPERTY(bool empty READ empty NOTIFY emptyChanged)

public:
    enum Role { AccountRole = Qt::UserRole + 1, ChatRole, NameRole, AvatarRole, PreviewRole, TimeRole, UnreadRole, MutedRole, PinnedRole, NetworkIconRole };

    ChatList(Link *link, Accounts *accounts, QObject *parent = nullptr);

    int rowCount(const QModelIndex &parent = {}) const override;
    QVariant data(const QModelIndex &index, int role) const override;
    QHash<int, QByteArray> roleNames() const override;

    void setQuery(const QString &query);
    bool empty() const { return all_.isEmpty(); }
    bool contains(const ChatKey &key) const { return all_.contains(key); }
    QJsonObject find(const ChatKey &key) const { return all_.value(key); }
    QList<QJsonObject> all() const { return all_.values(); }
    // The list the daemon gave. A chat it has reported since the connection was
    // made is newer than the list, and stays as it is.
    void replace(const QJsonArray &chats);
    // The times shown depend on what day it is.
    void refreshTimes();

Q_SIGNALS:
    void queryChanged();
    void emptyChanged();
    void updated(const QJsonObject &chat);
    void removed(const ChatKey &key);

private:
    bool shows(const QJsonObject &chat) const;
    bool before(const QJsonObject &a, const QJsonObject &b) const;
    void put(const QJsonObject &chat);
    void remove(const ChatKey &key);
    void rebuild();

    Accounts *accounts_;
    QHash<ChatKey, QJsonObject> all_;
    // An account that was removed is here without a chat.
    QSet<ChatKey> reported_;
    QList<ChatKey> shown_;
    QString query_;
};
