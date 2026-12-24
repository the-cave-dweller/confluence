// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#include "ChatList.h"

#include "Accounts.h"
#include "Link.h"
#include "Networks.h"

#include <QDateTime>
#include <QLocale>

namespace {

ChatKey keyOf(const QJsonObject &chat)
{
    return {chat["account"].toString(), chat["id"].toString()};
}

QString listTime(qint64 ts)
{
    if (ts <= 0)
        return {};
    const QDateTime when = QDateTime::fromMSecsSinceEpoch(ts), now = QDateTime::currentDateTime();
    if (when.date() == now.date())
        return when.toString(QStringLiteral("HH:mm"));
    if (when.daysTo(now) < 6)
        return QLocale().dayName(when.date().dayOfWeek(), QLocale::ShortFormat);
    return when.toString(QStringLiteral("d/M/yy"));
}

} // namespace

ChatList::ChatList(Link *link, Accounts *accounts, QObject *parent)
    : QAbstractListModel(parent)
    , accounts_(accounts)
{
    connect(link, &Link::upChanged, this, [this] { reported_.clear(); });
    connect(link, &Link::event, this, [this](const QJsonObject &event) {
        const QString kind = event["event"].toString();
        if (kind == QLatin1String("chat")) {
            const QJsonObject chat = event["chat"].toObject();
            reported_.insert(keyOf(chat));
            put(chat);
        } else if (kind == QLatin1String("chat_removed")) {
            const ChatKey key(event["account"].toString(), event["chat"].toString());
            reported_.insert(key);
            remove(key);
        }
    });
    // The mark of the network depends on what the account is.
    connect(accounts, &Accounts::changed, this, [this] {
        if (!shown_.isEmpty())
            Q_EMIT dataChanged(index(0), index(int(shown_.size()) - 1), {NetworkIconRole});
    });
    connect(accounts, &Accounts::removed, this, [this](const QString &account) {
        reported_.insert({account, {}});
        const QList<ChatKey> keys = all_.keys();
        for (const ChatKey &key : keys)
            if (key.first == account)
                remove(key);
    });
}

int ChatList::rowCount(const QModelIndex &parent) const
{
    return parent.isValid() ? 0 : int(shown_.size());
}

QVariant ChatList::data(const QModelIndex &index, int role) const
{
    if (!checkIndex(index, CheckIndexOption::IndexIsValid))
        return {};
    const QJsonObject chat = all_.value(shown_[index.row()]);
    switch (role) {
    case AccountRole:
        return chat["account"].toString();
    case ChatRole:
        return chat["id"].toString();
    case NameRole:
        return chat["name"].toString();
    case AvatarRole:
        return chat["avatar"].toString();
    case PreviewRole:
        return chat["preview"].toString();
    case TimeRole:
        return listTime(chat["last_ts"].toInteger());
    case UnreadRole:
        return chat["unread"].toInt();
    case MutedRole:
        return chat["muted"].toBool();
    case PinnedRole:
        return chat["pinned"].toBool();
    case NetworkIconRole:
        return networks::iconOf(networks::of(accounts_->find(chat["account"].toString())["protocol"].toString(), chat));
    }
    return {};
}

QHash<int, QByteArray> ChatList::roleNames() const
{
    return {{AccountRole, "account"}, {ChatRole, "chat"}, {NameRole, "name"}, {AvatarRole, "avatar"}, {PreviewRole, "preview"}, {TimeRole, "time"},
        {UnreadRole, "unread"}, {MutedRole, "muted"}, {PinnedRole, "pinned"}, {NetworkIconRole, "networkIcon"}};
}

bool ChatList::shows(const QJsonObject &chat) const
{
    if (query_.isEmpty())
        return !chat["archived"].toBool();
    return chat["name"].toString().contains(query_, Qt::CaseInsensitive);
}

bool ChatList::before(const QJsonObject &a, const QJsonObject &b) const
{
    const bool pa = a["pinned"].toBool(), pb = b["pinned"].toBool();
    return pa != pb ? pa : a["last_ts"].toInteger() > b["last_ts"].toInteger();
}

void ChatList::put(const QJsonObject &chat)
{
    const ChatKey key = keyOf(chat);
    const bool wasEmpty = all_.isEmpty();
    all_.insert(key, chat);
    const int from = int(shown_.indexOf(key));
    if (!shows(chat)) {
        if (from >= 0) {
            beginRemoveRows({}, from, from);
            shown_.removeAt(from);
            endRemoveRows();
        }
    } else {
        // Its place among the others.
        int to = 0;
        for (const ChatKey &other : std::as_const(shown_))
            if (other != key && before(all_.value(other), chat))
                ++to;
        if (from < 0) {
            beginInsertRows({}, to, to);
            shown_.insert(to, key);
            endInsertRows();
        } else {
            if (from != to) {
                beginMoveRows({}, from, from, {}, to > from ? to + 1 : to);
                shown_.move(from, to);
                endMoveRows();
            }
            Q_EMIT dataChanged(index(to), index(to));
        }
    }
    if (wasEmpty)
        Q_EMIT emptyChanged();
    Q_EMIT updated(chat);
}

void ChatList::remove(const ChatKey &key)
{
    if (!all_.contains(key))
        return;
    if (const int at = int(shown_.indexOf(key)); at >= 0) {
        beginRemoveRows({}, at, at);
        shown_.removeAt(at);
        endRemoveRows();
    }
    all_.remove(key);
    Q_EMIT removed(key);
    if (all_.isEmpty())
        Q_EMIT emptyChanged();
}

void ChatList::replace(const QJsonArray &chats)
{
    const QHash<ChatKey, QJsonObject> old = std::exchange(all_, {});
    for (const QJsonValue &value : chats) {
        const QJsonObject chat = value.toObject();
        if (const ChatKey key = keyOf(chat); !reported_.contains(key) && !reported_.contains({key.first, {}}))
            all_.insert(key, chat);
    }
    for (auto it = old.begin(); it != old.end(); ++it)
        if (reported_.contains(it.key()))
            all_.insert(it.key(), it.value());
    rebuild();
    for (auto it = old.begin(); it != old.end(); ++it)
        if (!all_.contains(it.key()))
            Q_EMIT removed(it.key());
    for (const QJsonObject &chat : std::as_const(all_))
        Q_EMIT updated(chat);
    Q_EMIT emptyChanged();
}

void ChatList::rebuild()
{
    beginResetModel();
    shown_.clear();
    for (auto it = all_.cbegin(); it != all_.cend(); ++it)
        if (shows(it.value()))
            shown_.append(it.key());
    std::sort(shown_.begin(), shown_.end(), [this](const ChatKey &a, const ChatKey &b) { return before(all_.value(a), all_.value(b)); });
    endResetModel();
}

void ChatList::setQuery(const QString &query)
{
    if (query == query_)
        return;
    query_ = query;
    rebuild();
    Q_EMIT queryChanged();
}

void ChatList::refreshTimes()
{
    if (!shown_.isEmpty())
        Q_EMIT dataChanged(index(0), index(int(shown_.size()) - 1), {TimeRole});
}
