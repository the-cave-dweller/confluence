// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#include "Targets.h"

#include "Accounts.h"
#include "Networks.h"

#include <algorithm>
#include <tuple>

Targets::Targets(ChatList *chats, Accounts *accounts, QObject *parent)
    : QAbstractListModel(parent)
    , chats_(chats)
    , accounts_(accounts)
{
}

QList<QJsonObject> Targets::choose(QList<QJsonObject> chats, const QString &query)
{
    chats.removeIf([wanted = query.trimmed()](const QJsonObject &chat) { return !chat["name"].toString().contains(wanted, Qt::CaseInsensitive); });
    const auto place = [](const QJsonObject &chat) {
        return std::tuple(chat["archived"].toBool(), !chat["pinned"].toBool(), -chat["last_ts"].toInteger(), chat["account"].toString(), chat["id"].toString());
    };
    std::sort(chats.begin(), chats.end(), [&place](const QJsonObject &a, const QJsonObject &b) { return place(a) < place(b); });
    return chats;
}

void Targets::open()
{
    query_.clear();
    fill();
}

void Targets::close()
{
    beginResetModel();
    shown_.clear();
    endResetModel();
    Q_EMIT queryChanged();
}

void Targets::setQuery(const QString &query)
{
    if (query == query_)
        return;
    query_ = query;
    fill();
}

void Targets::fill()
{
    beginResetModel();
    shown_ = choose(chats_->all(), query_);
    endResetModel();
    Q_EMIT queryChanged();
}

QVariant Targets::data(const QModelIndex &index, int role) const
{
    if (!checkIndex(index, CheckIndexOption::IndexIsValid))
        return {};
    const QJsonObject &chat = shown_[index.row()];
    const QJsonObject account = accounts_->find(chat["account"].toString());
    switch (role) {
    case AccountRole:
        return chat["account"].toString();
    case ChatRole:
        return chat["id"].toString();
    case NameRole:
        return chat["name"].toString();
    case AvatarRole:
        return chat["avatar"].toString();
    case OfRole:
        // Where more than one could be meant.
        return accounts_->raw().size() > 1 ? account["label"].toString() : QString();
    case NetworkIconRole:
        return networks::iconOf(networks::of(account["protocol"].toString(), chat));
    }
    return {};
}

QHash<int, QByteArray> Targets::roleNames() const
{
    return {{AccountRole, "account"}, {ChatRole, "chat"}, {NameRole, "name"}, {AvatarRole, "avatar"}, {OfRole, "of"}, {NetworkIconRole, "networkIcon"}};
}
