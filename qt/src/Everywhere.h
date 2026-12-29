// SPDX-License-Identifier: MIT
#pragma once
#include "ChatList.h"
#include "Paging.h"

#include <QAbstractListModel>
#include <QJsonArray>
#include <QJsonObject>
#include <QStringList>
#include <QTimer>
#include <functional>
#include <optional>

class Settings;
class Accounts;
class Link;

namespace search {

// What became of a message that was found.
struct Fate {
    enum Kind {
        Same,
        // It says something else, with what was looked for still in it.
        Told,
        // It was deleted, or does not say that any more.
        Gone,
    };
    Kind kind = Same;
    // As it is now, when it was told of.
    QJsonObject message;
};
// `now` is what the daemon tells of messages of that chat.
Fate fateOf(const QString &id, const QJsonArray &now, const QString &query);

} // namespace search

// What several accounts found, in one order: the newest first.
class Merge
{
public:
    explicit Merge(const QStringList &accounts = {});

    // Where a page starts, and in which account.
    struct Page {
        QString account;
        Back::From from;
        bool operator==(const Page &) const = default;
    };
    // The pages without which it is not known what comes next, each once.
    QList<Page> needed();
    void took(const QString &account, const QJsonArray &page, bool more);
    // An account that cannot answer does not hold up the others.
    void gaveUp(const QString &account);
    // Changes what is not shown yet. One goes where `keep` says no.
    void retain(const std::function<bool(QJsonObject &message)> &keep);
    // The next message, unless one that is still to come may be newer.
    std::optional<QJsonObject> next();
    bool isOver() const;

private:
    struct Source {
        QString account;
        Back back;
        // Not shown yet, the newest first.
        QList<QJsonObject> waiting;
    };
    Source *of(const QString &account);
    QList<Source> sources_;
};

// `Everywhere` in QML: the messages that the search over the chat list finds
// in every account. Those of the search before stay until there are others.
class Everywhere : public QAbstractListModel
{
    Q_OBJECT
    // Whether some account has not said yet what it finds.
    Q_PROPERTY(bool looking READ looking NOTIFY stateChanged)
    Q_PROPERTY(int count READ count NOTIFY stateChanged)
public:
    enum Role { AccountRole = Qt::UserRole + 1, ChatRole, MessageRole, NameRole, AvatarRole, ArchivedRole, TimeRole, SenderRole, TextRole, NetworkIconRole, NetworkColorRole };

    Everywhere(Link *link, Accounts *accounts, ChatList *chats, Settings *settings = nullptr, QObject *parent = nullptr);

    bool looking() const { return wait_.isActive() || !merge_.isOver(); }
    int count() const { return int(rows_.size()); }
    // The end of the list is near.
    Q_INVOKABLE void more();

    int rowCount(const QModelIndex &parent = {}) const override { return parent.isValid() ? 0 : count(); }
    QVariant data(const QModelIndex &index, int role) const override;
    QHash<int, QByteArray> roleNames() const override;

    // How long after the last letter it is looked for. Tests shorten it.
    static inline int waitMs = 250;

Q_SIGNALS:
    void stateChanged();
    void toast(const QString &text);

private:
    void lookFor(const QString &query);
    void begin();
    void lookAgain();
    void clear();
    // Shows what there is up to the number wanted, and asks for what is
    // missing.
    void fill();
    void ask();
    void hear(const QJsonObject &event);
    // Takes off what is `gone`, also from what waits to be shown. `query`: what
    // the message was found with.
    void drop(const std::function<bool(const QJsonObject &message, const QString &query)> &gone);

    Link *link_;
    Accounts *accounts_;
    ChatList *chats_;
    Settings *settings_;
    QStringList sources() const;
    QStringList active_;
    // What is looked for, and what the rows were found with.
    QString query_, found_;
    Merge merge_;
    QList<QJsonObject> rows_;
    // How many of them there are to be.
    int wanted_ = Back::FOUND;
    // The rows are still those of the search before.
    bool old_ = false;
    // Goes up with every search, so that late answers are dropped.
    int turn_ = 0;
    QTimer wait_;
};
