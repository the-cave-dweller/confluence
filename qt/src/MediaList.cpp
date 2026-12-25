// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#include "MediaList.h"

#include "Link.h"
#include "Links.h"
#include "Log.h"
#include "Messages.h"
#include "Texts.h"
#include "Transfers.h"

#include <algorithm>

namespace {

// What a message with a link has in it, for the daemon to look for.
const QString LINK = QStringLiteral("http");

// Where one goes in a list with the newest first. Those of one time, as the
// pictures of an album often are, go by the number their network gave them. Of
// equal ones it is the newest, or the oldest when it comes with a page.
int placeOf(const QList<Conversation::Item> &list, const Place &place, bool paged)
{
    const auto newer = [&](const Conversation::Item &item) { return paged ? item.place >= place : item.place > place; };
    return int(std::partition_point(list.begin(), list.end(), newer) - list.begin());
}

} // namespace

MediaList::MediaList(Link *link, Conversation *chat, const QStringList &kinds, QObject *parent)
    : QAbstractListModel(parent)
    , link_(link)
    , chat_(chat)
    , kinds_(kinds)
{
    connect(link, &Link::event, this, &MediaList::hear);
    connect(chat, &Conversation::detailsChanged, this, [this] {
        if (!items_.isEmpty())
            Q_EMIT dataChanged(index(0), index(int(items_.size()) - 1), {Conversation::FaceRole});
    });
    connect(chat, &Conversation::fileChanged, this, [this](const QString &message) {
        if (message.isEmpty() && !items_.isEmpty())
            Q_EMIT dataChanged(index(0), index(int(items_.size()) - 1));
        else if (const int at = find(message); at >= 0)
            Q_EMIT dataChanged(index(at), index(at));
    });
}

void MediaList::start(const std::optional<Conversation::Item> &before)
{
    stop();
    running_ = chat_->isOpen() && link_->has(QStringLiteral("search"));
    if (before)
        back_ = Back(before->place.time, before->message["id"].toString());
    Q_EMIT stateChanged();
}

void MediaList::stop()
{
    ++turn_;
    running_ = false;
    beginResetModel();
    items_.clear();
    endResetModel();
    back_ = {};
    expected_.clear();
    Q_EMIT stateChanged();
}

void MediaList::more()
{
    if (!running_)
        return;
    const std::optional<Back::From> from = back_.ask();
    if (!from)
        return;
    Q_EMIT stateChanged();
    QJsonObject request{{"account", chat_->account()}, {"chat", chat_->chat()}, {"before", from->before ? QJsonValue(*from->before) : QJsonValue()},
        {"before_id", from->before ? QJsonValue(from->id) : QJsonValue()}};
    if (kinds_.isEmpty()) {
        request["method"] = "search_messages";
        request["query"] = LINK;
        request["limit"] = Back::FOUND;
    } else {
        request["method"] = "list_media";
        request["kinds"] = QJsonArray::fromStringList(kinds_);
        request["limit"] = Back::MEDIA;
    }
    link_->request(request, this, [this, turn = turn_](const QJsonObject &answer, const QString &error) {
        if (turn != turn_)
            return;
        if (!error.isEmpty()) {
            qCWarning(LOG) << "[media] asking for the media of a conversation:" << error;
            back_.failed();
            Q_EMIT toast(daemonText(error));
            Q_EMIT stateChanged();
            return;
        }
        const QJsonArray page = answer["messages"].toArray();
        const qsizetype before = items_.size();
        for (const QJsonValue &message : page) {
            // What was reported while the page was on its way is newer. What was
            // looked for may be there without being a link.
            if (find(message["id"].toString()) >= 0 || !belongs(kinds_, message.toObject()))
                continue;
            // The daemon goes by the ids of those of one time, so they may
            // belong among the ones of the page before.
            const Conversation::Item item = Conversation::itemOf(message.toObject());
            const int at = placeOf(items_, item.place, true);
            beginInsertRows({}, at, at);
            items_.insert(at, item);
            endInsertRows();
        }
        const QJsonValue last = page.isEmpty() ? QJsonValue() : page.last();
        back_.took(page.isEmpty() ? std::nullopt : std::optional(Back::From{last["ts"].toInteger(), last["id"].toString()}), answer["more"].toBool());
        Q_EMIT stateChanged();
        // Nobody scrolls for more of nothing.
        if (items_.size() == before)
            more();
        Q_EMIT paged();
    });
}

QStringList MediaList::linksOf(const QJsonObject &message)
{
    return links::of(messages::textOf(message));
}

bool MediaList::belongs(const QStringList &kinds, const QJsonObject &message)
{
    return kinds.isEmpty() ? !linksOf(message).isEmpty() : messages::isMedia(message) && kinds.contains(messages::kindOf(message));
}

int MediaList::find(const QString &id) const
{
    for (int i = 0; i < items_.size(); ++i)
        if (items_[i].message["id"].toString() == id)
            return i;
    return -1;
}

MediaList::Change MediaList::change(const QList<Conversation::Item> &list, const QJsonObject &message, bool belongs, bool ended)
{
    const QString id = message["id"].toString(), replaced = message["replaces"].toString();
    for (int at = 0; at < list.size(); ++at)
        if (const QString known = list[at].message["id"].toString(); known == id || (!replaced.isEmpty() && known == replaced))
            return {belongs ? Change::Replace : Change::Remove, at};
    if (!belongs)
        return {};
    const int at = placeOf(list, {message["ts"].toInteger(), message["order"].toInteger()}, false);
    // One from before the list comes with its page.
    return at == list.size() && !ended ? Change{} : Change{Change::Insert, at};
}

void MediaList::hear(const QJsonObject &event)
{
    const QString kind = event["event"].toString();
    if (kind == QLatin1String("media_removed")) {
        lookAgain();
        return;
    }
    if (!running_ || event["account"].toString() != chat_->account() || event["chat"].toString() != chat_->chat())
        return;
    if (kind == QLatin1String("messages")) {
        const QJsonArray messages = event["messages"].toArray();
        for (const QJsonValue &message : messages)
            take(message.toObject());
    } else if (kind == QLatin1String("message_removed")) {
        if (const int at = find(event["message"].toString()); at >= 0)
            drop(at);
    }
}

void MediaList::take(const QJsonObject &message)
{
    const Change change = this->change(items_, message, belongs(kinds_, message), back_.ended());
    switch (change.what) {
    case Change::Replace: {
        const Conversation::Item item = Conversation::itemOf(message);
        items_[change.at] = item;
        Q_EMIT dataChanged(index(change.at), index(change.at));
        if (item.here && expected_ == message["id"].toString()) {
            expected_.clear();
            chat_->present(item, true);
        }
        break;
    }
    case Change::Insert:
        beginInsertRows({}, change.at, change.at);
        items_.insert(change.at, Conversation::itemOf(message));
        endInsertRows();
        Q_EMIT stateChanged();
        break;
    case Change::Remove:
        drop(change.at);
        break;
    case Change::Nothing:
        break;
    }
}

void MediaList::drop(int at)
{
    beginRemoveRows({}, at, at);
    items_.removeAt(at);
    endRemoveRows();
    Q_EMIT stateChanged();
}

// Files of any conversation were deleted.
void MediaList::lookAgain()
{
    for (int row = 0; row < items_.size(); ++row) {
        if (messages::hasFile(items_[row].message) == items_[row].here)
            continue;
        items_[row] = Conversation::itemOf(items_[row].message);
        Q_EMIT dataChanged(index(row), index(row));
    }
}

void MediaList::touch(const QString &message)
{
    const int at = find(message);
    if (at < 0)
        return;
    expected_.clear();
    const Conversation::Item item = items_[at];
    const QString view = chat_->look(item, Conversation::ViewRole).toString();
    if (view == QLatin1String("here")) {
        chat_->present(item, false);
    } else if (view == QLatin1String("waiting") || view == QLatin1String("downloading")) {
        chat_->stopFile(item);
    } else {
        expected_ = message;
        chat_->bring(chat_->key(), message, [this, message](const QString &error) {
            if (error.isEmpty())
                return;
            if (expected_ == message)
                expected_.clear();
            if (!media::isSilent(error))
                Q_EMIT toast(daemonText(error));
        });
    }
}

QList<QJsonObject> MediaList::since(const QString &message) const
{
    QList<QJsonObject> out;
    for (int row = find(message); row >= 0; --row)
        out.append(items_[row].message);
    return out;
}

QVariant MediaList::data(const QModelIndex &index, int role) const
{
    if (!checkIndex(index, CheckIndexOption::IndexIsValid))
        return {};
    const Conversation::Item &item = items_[index.row()];
    switch (role) {
    case AboutRole:
        return chat_->about(item.message);
    case LinksRole:
        return linksOf(item.message);
    case BesidesRole: {
        const QString said = messages::textOf(item.message);
        QString besides = said;
        const QList<links::Range> found = links::find(said);
        for (auto at = found.crbegin(); at != found.crend(); ++at)
            besides.remove(at->at, at->length);
        return besides.trimmed().isEmpty() ? QString() : messages::oneLine(said.trimmed());
    }
    }
    return chat_->look(item, role);
}

QHash<int, QByteArray> MediaList::roleNames() const
{
    QHash<int, QByteArray> names = chat_->roleNames();
    names[AboutRole] = "about";
    names[LinksRole] = "links";
    names[BesidesRole] = "besides";
    return names;
}

Shared::Shared(Link *link, Conversation *chat, QObject *parent)
    : QObject(parent)
    , looks_(link, chat, {QStringLiteral("image"), QStringLiteral("video")}, this)
    , files_(link, chat, {QStringLiteral("file")}, this)
    , sounds_(link, chat, {QStringLiteral("voice"), QStringLiteral("audio")}, this)
    , links_(link, chat, this)
{
    for (MediaList *list : all())
        connect(list, &MediaList::toast, this, &Shared::toast);
}

void Shared::open()
{
    for (MediaList *list : all())
        list->start();
}

void Shared::close()
{
    for (MediaList *list : all())
        list->stop();
}
