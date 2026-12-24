// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#pragma once
#include "ChatList.h"

// `Targets` in QML: every conversation of every account, to forward a message
// to one. In the order of the list of chats, the archived ones at the end.
class Targets : public QAbstractListModel
{
    Q_OBJECT
    Q_PROPERTY(QString query READ query WRITE setQuery NOTIFY queryChanged)
    // How many there are: it holds them only while it is open.
    Q_PROPERTY(int count READ count NOTIFY queryChanged)
public:
    enum Role { AccountRole = Qt::UserRole + 1, ChatRole, NameRole, AvatarRole, OfRole, NetworkIconRole };

    Targets(ChatList *chats, Accounts *accounts, QObject *parent = nullptr);

    Q_INVOKABLE void open();
    Q_INVOKABLE void close();
    QString query() const { return query_; }
    void setQuery(const QString &query);
    int count() const { return int(shown_.size()); }

    int rowCount(const QModelIndex &parent = {}) const override { return parent.isValid() ? 0 : int(shown_.size()); }
    QVariant data(const QModelIndex &index, int role) const override;
    QHash<int, QByteArray> roleNames() const override;

    // Which chats to offer, in which order.
    static QList<QJsonObject> choose(QList<QJsonObject> chats, const QString &query);

Q_SIGNALS:
    void queryChanged();

private:
    void fill();

    ChatList *chats_;
    Accounts *accounts_;
    QString query_;
    QList<QJsonObject> shown_;
};
