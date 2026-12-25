// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#include "Members.h"

#include "Details.h"
#include "Fold.h"
#include "Texts.h"

#include <algorithm>
#include <utility>

QString members::name(Act act)
{
    switch (act) {
    case Act::Message:
        return QStringLiteral("message");
    case Act::MakeAdmin:
        return QStringLiteral("make-admin");
    case Act::NoAdmin:
        return QStringLiteral("no-admin");
    case Act::Remove:
        return QStringLiteral("remove");
    }
    return {};
}

QString members::label(Act act)
{
    switch (act) {
    case Act::Message:
        return text("Message");
    case Act::MakeAdmin:
        return text("Make admin");
    case Act::NoAdmin:
        return text("Remove as admin");
    case Act::Remove:
        return text("Remove from the group");
    }
    return {};
}

QString members::icon(Act act)
{
    switch (act) {
    case Act::Message:
        return QStringLiteral("chat");
    case Act::MakeAdmin:
        return QStringLiteral("star");
    case Act::NoAdmin:
        return QStringLiteral("star-off");
    case Act::Remove:
        return QStringLiteral("minus");
    }
    return {};
}

QString members::role(const QJsonObject &member)
{
    const QString role = member["role"].toString(QStringLiteral("member"));
    return role == QLatin1String("member") && member["admin"].toBool() ? QStringLiteral("admin") : role;
}

QString members::mark(const QJsonObject &member)
{
    const QString is = role(member);
    return is == QLatin1String("owner") ? text("Owner") : is == QLatin1String("admin") ? text("Admin") : QString();
}

QList<members::Act> members::acts(const QJsonObject &account, const QJsonObject &chat, const QJsonObject &member, const std::function<bool(const QString &)> &has)
{
    const QString is = role(member);
    const bool plain = is == QLatin1String("member"), admin = is == QLatin1String("admin");
    if (member["me"].toBool() || is == QLatin1String("owner"))
        return {};
    const auto may = [&](const char *what) { return details::may(account, chat, what, has); };
    const std::pair<Act, bool> all[] = {
        {Act::Message, has(QStringLiteral("contacts")) && account["features"]["contacts"].toBool()},
        {Act::MakeAdmin, plain && may("admin.roles")},
        {Act::NoAdmin, admin && may("admin.roles")},
        {Act::Remove, (plain || admin || is == QLatin1String("restricted")) && may("admin.remove")},
    };
    QList<Act> out;
    for (const auto &[act, there] : all)
        if (there)
            out.append(act);
    return out;
}

std::optional<qint64> members::partly(qint64 here, qint64 count)
{
    return here > 0 && count > here ? std::optional(count) : std::nullopt;
}

bool members::matches(const QJsonObject &member, const QString &wanted)
{
    const auto has = [&wanted](const QString &text) { return search::fold(text).contains(wanted); };
    return (member["me"].toBool() && has(text("You"))) || has(member["name"].toString()) || has(member["detail"].toString());
}

QJsonObject MemberList::find(const QString &member) const
{
    const auto at = std::find_if(all_.begin(), all_.end(), [&member](const Row &row) { return row.id() == member; });
    return at == all_.end() ? QJsonObject() : at->member;
}

void MemberList::setQuery(const QString &query)
{
    if (query == query_)
        return;
    query_ = query;
    settle();
    Q_EMIT queryChanged();
    Q_EMIT changed();
}

void MemberList::show(const QJsonArray &members, const std::function<bool(const QJsonObject &)> &able)
{
    QList<Row> all;
    QSet<QString> known;
    for (const QJsonValue &one : members)
        if (const QString id = one["id"].toString(); !known.contains(id)) {
            known.insert(id);
            all.append({one.toObject(), able(one.toObject())});
        }
    if (all == all_)
        return;
    all_ = all;
    // The field is not there any more, nor what was written in it.
    const bool freed = !many() && !query_.isEmpty();
    if (freed)
        query_.clear();
    settle();
    if (freed)
        Q_EMIT queryChanged();
    Q_EMIT changed();
}

void MemberList::clear()
{
    if (all_.isEmpty() && query_.isEmpty() && busy_.isEmpty())
        return;
    beginResetModel();
    all_.clear();
    shown_.clear();
    busy_.clear();
    query_.clear();
    endResetModel();
    Q_EMIT queryChanged();
    Q_EMIT changed();
}

void MemberList::settle()
{
    const QString wanted = search::wanted(query_);
    QList<Row> found;
    std::copy_if(all_.begin(), all_.end(), std::back_inserter(found), [&wanted](const Row &row) { return wanted.isEmpty() || members::matches(row.member, wanted); });
    const auto placeIn = [](const QList<Row> &rows, const QString &id, qsizetype from) {
        for (qsizetype at = from; at < rows.size(); ++at)
            if (rows[at].id() == id)
                return int(at);
        return -1;
    };
    for (int at = int(shown_.size()); at-- > 0;) {
        if (placeIn(found, shown_.at(at).id(), 0) >= 0)
            continue;
        beginRemoveRows({}, at, at);
        shown_.removeAt(at);
        endRemoveRows();
    }
    for (int at = 0; at < found.size(); ++at) {
        const int from = placeIn(shown_, found[at].id(), at);
        if (from < 0) {
            beginInsertRows({}, at, at);
            shown_.insert(at, found[at]);
            endInsertRows();
            continue;
        }
        if (from != at) {
            beginMoveRows({}, from, from, {}, at);
            shown_.move(from, at);
            endMoveRows();
        }
        if (shown_.at(at) == found[at])
            continue;
        shown_[at] = found[at];
        Q_EMIT dataChanged(index(at), index(at));
    }
}

void MemberList::setBusy(const QString &member, bool busy)
{
    if (busy == isBusy(member))
        return;
    if (busy)
        busy_.insert(member);
    else
        busy_.remove(member);
    for (int row = 0; row < shown_.size(); ++row)
        if (shown_.at(row).id() == member)
            Q_EMIT dataChanged(index(row), index(row), {BusyRole});
}

QVariant MemberList::data(const QModelIndex &index, int role) const
{
    if (!checkIndex(index, CheckIndexOption::IndexIsValid))
        return {};
    const Row &row = shown_[index.row()];
    const QJsonObject &member = row.member;
    const bool me = member["me"].toBool();
    switch (role) {
    case MemberRole:
        return row.id();
    case NameRole:
        return me ? text("You") : member["name"].toString();
    case FaceRole:
        return member["name"].toString();
    case DetailRole:
        // Somebody without a name is called by it already.
        return me || member["detail"] == member["name"] ? QString() : member["detail"].toString();
    case AvatarRole:
        return member["avatar"].toString();
    case MarkRole:
        return members::mark(member);
    case AbleRole:
        return row.able;
    case BusyRole:
        return isBusy(row.id());
    }
    return {};
}

QHash<int, QByteArray> MemberList::roleNames() const
{
    return {{MemberRole, "member"}, {NameRole, "name"}, {FaceRole, "face"}, {DetailRole, "detail"}, {AvatarRole, "avatar"}, {MarkRole, "mark"}, {AbleRole, "able"},
        {BusyRole, "busy"}};
}
