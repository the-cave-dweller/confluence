// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#pragma once
#include "ChatList.h"

#include <QAbstractListModel>
#include <QSet>
#include <QSize>
#include <QVariantList>

class Accounts;
class Link;

// `Chat` in QML: the conversation on screen. As a model it lists its
// messages, the newest first, for a list that grows upwards.
class Conversation : public QAbstractListModel
{
    Q_OBJECT
    Q_PROPERTY(bool open READ isOpen NOTIFY opened)
    Q_PROPERTY(QString account READ account NOTIFY opened)
    Q_PROPERTY(QString chat READ chat NOTIFY opened)
    Q_PROPERTY(QString name READ name NOTIFY headerChanged)
    Q_PROPERTY(QString avatar READ avatar NOTIFY headerChanged)
    Q_PROPERTY(QString detail READ detail NOTIFY headerChanged)
    Q_PROPERTY(bool calls READ calls NOTIFY headerChanged)
    Q_PROPERTY(bool loading READ loading NOTIFY loadingChanged)
    Q_PROPERTY(bool more READ more NOTIFY loadingChanged)
    // {id, who, what} of the message being replied to, or empty.
    Q_PROPERTY(QVariantMap reply READ reply NOTIFY replyChanged)

public:
    enum Role {
        IdRole = Qt::UserRole + 1, KindRole, OutgoingRole, BodyRole, SenderRole, TimeRole, DayRole, StatusRole, EditedRole, ReactionsRole,
        QuotedRole, QuoteWhoRole, QuoteWhatRole, PathRole, AnimatedRole, WidthRole, HeightRole, FileRole, FetchRole, FetchingRole, LengthRole, WaveformRole, MenuRole,
    };

    Conversation(Link *link, Accounts *accounts, ChatList *chats, QObject *parent = nullptr);

    int rowCount(const QModelIndex &parent = {}) const override;
    QVariant data(const QModelIndex &index, int role) const override;
    QHash<int, QByteArray> roleNames() const override;

    bool isOpen() const { return !chat_.isEmpty(); }
    ChatKey key() const { return {account(), chat()}; }
    QString account() const { return chat_["account"].toString(); }
    QString chat() const { return chat_["id"].toString(); }
    QString name() const { return chat_["name"].toString(); }
    QString avatar() const { return chat_["avatar"].toString(); }
    QString detail() const;
    bool calls() const;
    bool loading() const { return loading_; }
    bool more() const { return storeMore_ || netMore_; }
    QVariantMap reply() const { return reply_; }

    void show(const QJsonObject &chat);
    void close();

    Q_INVOKABLE void loadOlder();
    // Whether something is being written, for the other side to see.
    Q_INVOKABLE void writing(bool active);
    Q_INVOKABLE void replyTo(const QString &message);
    Q_INVOKABLE void sendText(const QString &body);
    Q_INVOKABLE void sendFile(const QUrl &file);
    Q_INVOKABLE void sendSticker(const QString &sticker);
    void sendMedia(const QJsonObject &media);
    Q_INVOKABLE void call(bool video);
    Q_INVOKABLE void fetch(const QString &message);
    Q_INVOKABLE void react(const QString &message, const QString &emoji);
    Q_INVOKABLE void saveSticker(const QString &message, const QString &network);
    // {text, mine, keep: [{network, title, icon}]}: what the menu of a
    // message offers beyond replying.
    Q_INVOKABLE QVariantMap menuOf(const QString &message) const;

Q_SIGNALS:
    void opened();
    void headerChanged();
    void loadingChanged();
    void replyChanged();
    // The user sent something: show the end of the list.
    void sent();
    // Something arrived from the other side.
    void received();
    void toast(const QString &text);

private:
    struct Item {
        QJsonObject message;
        QSize size;
        bool animated = false;
    };
    int find(const QString &id) const;
    void put(const QJsonObject &message);
    void take(const QString &id);
    void changedAt(int row, const QList<int> &roles = {});
    void setLoading(bool loading);
    void page(const QJsonArray &messages);
    void deliver(const QJsonObject &request, const char *failure);
    QJsonObject about(const char *method) const;

    Link *link_;
    Accounts *accounts_;
    QJsonObject chat_;
    QList<Item> items_;
    QStringList typing_;
    QVariantMap reply_;
    QSet<QString> fetched_, fetching_;
    bool storeMore_ = false, netMore_ = false, loading_ = false, writing_ = false;
    // Goes up with every change of chat, so late replies are dropped.
    int generation_ = 0;
};
