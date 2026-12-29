// SPDX-License-Identifier: MIT
#include "Everywhere.h"

#include "Accounts.h"
#include "Explain.h"
#include "Found.h"
#include "Link.h"
#include "Messages.h"
#include "Networks.h"
#include "Rights.h"
#include "Settings.h"

#include <algorithm>

namespace {

// Letters shown before a match: the list is narrow.
constexpr qsizetype BEFORE = 10;

ChatKey chatOf(const QJsonObject &message)
{
    return {message["account"].toString(), message["chat"].toString()};
}

} // namespace

search::Fate search::fateOf(const QString &id, const QJsonArray &now, const QString &query)
{
    Fate out;
    // The last word counts.
    for (const QJsonValue &message : now)
        if (message["id"].toString() == id)
            out = {Fate::Told, message.toObject()};
    // The daemon looks for just that in the text, in upper or in lower case.
    if (out.kind == Fate::Told && !messages::textOf(out.message).contains(query, Qt::CaseInsensitive))
        out.kind = Fate::Gone;
    return out;
}

Merge::Merge(const QStringList &accounts)
{
    for (const QString &account : accounts)
        sources_.append(Source{account, {}, {}});
}

Merge::Source *Merge::of(const QString &account)
{
    const auto source = std::find_if(sources_.begin(), sources_.end(), [&account](const Source &one) { return one.account == account; });
    return source == sources_.end() ? nullptr : &*source;
}

QList<Merge::Page> Merge::needed()
{
    QList<Page> out;
    for (Source &source : sources_)
        if (source.waiting.isEmpty())
            if (const std::optional<Back::From> from = source.back.ask())
                out.append({source.account, *from});
    return out;
}

void Merge::took(const QString &account, const QJsonArray &page, bool more)
{
    Source *source = of(account);
    if (!source)
        return;
    for (const QJsonValue &message : page)
        source->waiting.append(message.toObject());
    const QJsonValue last = page.isEmpty() ? QJsonValue() : page.last();
    source->back.took(page.isEmpty() ? std::nullopt : std::optional(Back::From{last["ts"].toInteger(), last["id"].toString()}), more);
}

void Merge::gaveUp(const QString &account)
{
    if (Source *source = of(account))
        source->back.end();
}

void Merge::retain(const std::function<bool(QJsonObject &message)> &keep)
{
    for (Source &source : sources_) {
        QList<QJsonObject> kept;
        for (QJsonObject &message : source.waiting)
            if (keep(message))
                kept.append(message);
        source.waiting = kept;
    }
}

std::optional<QJsonObject> Merge::next()
{
    Source *newest = nullptr;
    for (Source &source : sources_) {
        if (source.waiting.isEmpty()) {
            if (!source.back.ended())
                return {};
            continue;
        }
        // Of two with one time, the one of the account linked first.
        if (!newest || source.waiting.first()["ts"].toInteger() > newest->waiting.first()["ts"].toInteger())
            newest = &source;
    }
    return newest ? std::optional(newest->waiting.takeFirst()) : std::nullopt;
}

bool Merge::isOver() const
{
    return std::all_of(sources_.begin(), sources_.end(), [](const Source &source) { return source.waiting.isEmpty() && source.back.ended(); });
}

Everywhere::Everywhere(Link *link, Accounts *accounts, ChatList *chats, Settings *settings, QObject *parent)
    : QAbstractListModel(parent)
    , link_(link)
    , accounts_(accounts)
    , chats_(chats)
    , settings_(settings)
{
    auto refresh = [this] {
        if (!query_.isEmpty() && active_ != sources()) {
            clear();
            lookAgain();
        }
    };
    connect(accounts, &Accounts::changed, this, refresh);
    if (settings)
        connect(settings, &Settings::changed, this, refresh);
    wait_.setSingleShot(true);
    connect(&wait_, &QTimer::timeout, this, &Everywhere::begin);
    connect(chats, &ChatList::queryChanged, this, [this] { lookFor(chats_->searching() ? chats_->query().trimmed() : QString()); });
    connect(chats, &ChatList::removed, this, [this](const ChatKey &key) {
        drop([&key](const QJsonObject &message, const QString &) { return chatOf(message) == key; });
    });
    connect(chats, &ChatList::renamed, this, &Everywhere::lookAgain);
    connect(link, &Link::event, this, &Everywhere::hear);
}

void Everywhere::lookFor(const QString &query)
{
    if (query == query_)
        return;
    query_ = query;
    ++turn_;
    merge_ = Merge();
    wanted_ = Back::FOUND;
    old_ = !rows_.isEmpty();
    if (query_.isEmpty()) {
        wait_.stop();
        clear();
    } else {
        wait_.start(waitMs);
    }
    Q_EMIT stateChanged();
}

// What was found of a chat that has another id may have others too. It stays
// until the new ones are in.
void Everywhere::lookAgain()
{
    if (query_.isEmpty() || wait_.isActive())
        return;
    ++turn_;
    wanted_ = Back::FOUND;
    old_ = !rows_.isEmpty();
    begin();
}

QStringList Everywhere::sources() const
{
    QStringList accounts;
    if (!link_->has(QStringLiteral("search"))) return accounts;
    const bool routes = settings_ && link_->has(QStringLiteral("whatsapp_mode"));
    for (const QJsonValue &account : accounts_->raw()) {
        if (!routes || networks::uses(account.toObject(), settings_->raw()))
            accounts.append(account["id"].toString());
    }
    return accounts;
}

void Everywhere::begin()
{
    active_ = sources();
    merge_ = Merge(active_);
    fill();
}

void Everywhere::clear()
{
    old_ = false;
    if (rows_.isEmpty())
        return;
    beginResetModel();
    rows_.clear();
    endResetModel();
}

void Everywhere::more()
{
    if (old_ || count() < wanted_ || merge_.isOver())
        return;
    wanted_ += Back::FOUND;
    fill();
}

void Everywhere::fill()
{
    const int have = old_ ? 0 : count();
    QList<QJsonObject> found;
    while (have + found.size() < wanted_) {
        const std::optional<QJsonObject> message = merge_.next();
        if (!message)
            break;
        if (chats_->contains(chatOf(*message)))
            found.append(*message);
    }
    if (old_ && (merge_.isOver() || !found.isEmpty()))
        clear();
    if (!found.isEmpty()) {
        found_ = query_;
        beginInsertRows({}, count(), count() + int(found.size()) - 1);
        rows_ += found;
        endInsertRows();
    }
    ask();
    Q_EMIT stateChanged();
}

void Everywhere::ask()
{
    if (!old_ && count() >= wanted_)
        return;
    const QList<Merge::Page> pages = merge_.needed();
    for (const Merge::Page &page : pages) {
        const QJsonObject request{{"method", "search_messages"}, {"account", page.account}, {"chat", QJsonValue::Null}, {"query", query_},
            {"before", page.from.before ? QJsonValue(*page.from.before) : QJsonValue()}, {"before_id", page.from.before ? QJsonValue(page.from.id) : QJsonValue()},
            {"limit", Back::FOUND}};
        link_->request(request, this, [this, account = page.account, turn = turn_](const QJsonObject &answer, const QString &error) {
            if (turn != turn_)
                return;
            if (error.isEmpty()) {
                merge_.took(account, answer["messages"].toArray(), answer["more"].toBool());
            } else {
                merge_.gaveUp(account);
                Q_EMIT toast(explain(error, "Could not search"));
            }
            fill();
        });
    }
}

// What was found follows what becomes of it: an edit and a deletion for
// everyone are told as messages that are there.
void Everywhere::hear(const QJsonObject &event)
{
    if (query_.isEmpty())
        return;
    const QString kind = event["event"].toString();
    const ChatKey chat(event["account"].toString(), event["chat"].toString());
    if (kind == QLatin1String("message_removed"))
        drop([&chat, id = event["message"].toString()](const QJsonObject &message, const QString &) {
            return chatOf(message) == chat && message["id"].toString() == id;
        });
    if (kind != QLatin1String("messages"))
        return;
    const QJsonArray now = event["messages"].toArray();
    const auto fate = [&chat, &now](const QJsonObject &message, const QString &query) {
        return chatOf(message) == chat ? search::fateOf(message["id"].toString(), now, query) : search::Fate();
    };
    drop([&fate](const QJsonObject &message, const QString &query) { return fate(message, query).kind == search::Fate::Gone; });
    for (int row = 0; row < count(); ++row)
        if (const search::Fate is = fate(rows_[row], found_); is.kind == search::Fate::Told) {
            rows_[row] = is.message;
            Q_EMIT dataChanged(index(row), index(row));
        }
    merge_.retain([this, &fate](QJsonObject &message) {
        if (const search::Fate is = fate(message, query_); is.kind == search::Fate::Told)
            message = is.message;
        return true;
    });
}

void Everywhere::drop(const std::function<bool(const QJsonObject &message, const QString &query)> &gone)
{
    merge_.retain([this, &gone](QJsonObject &message) { return !gone(message, query_); });
    bool dropped = false;
    for (int row = count() - 1; row >= 0; --row) {
        if (!gone(rows_[row], found_))
            continue;
        beginRemoveRows({}, row, row);
        rows_.removeAt(row);
        endRemoveRows();
        dropped = true;
    }
    if (!dropped)
        return;
    // Others take their places: `more` goes on only from a whole page.
    if (old_)
        Q_EMIT stateChanged();
    else
        fill();
}

QVariant Everywhere::data(const QModelIndex &index, int role) const
{
    if (!checkIndex(index, CheckIndexOption::IndexIsValid))
        return {};
    const QJsonObject &message = rows_[index.row()];
    const QJsonObject chat = chats_->find(chatOf(message));
    switch (role) {
    case AccountRole:
        return message["account"].toString();
    case ChatRole:
        return message["chat"].toString();
    case MessageRole:
        return message["id"].toString();
    case NameRole:
        return chat["name"].toString();
    case AvatarRole:
        return chat["avatar"].toString();
    case ArchivedRole:
        return chat["archived"].toBool();
    case TimeRole:
        return ChatList::listTime(message["ts"].toInteger());
    case SenderRole:
        // With one other person there is nobody to tell apart.
        return message["outgoing"].toBool() || !rights::isDirect(chat) ? messages::senderOf(message) : QString();
    case TextRole:
        return Excerpt::of(messages::bodyOf(message), found_, BEFORE).styled();
    case NetworkIconRole:
        if (const QString network = chats_->networkOf(chat); !network.isEmpty())
            return networks::iconOf(network);
        return QString();
    case NetworkColorRole:
        return networks::colorOf(chats_->networkOf(chat));
    }
    return {};
}

QHash<int, QByteArray> Everywhere::roleNames() const
{
    return {{AccountRole, "account"}, {ChatRole, "chat"}, {MessageRole, "message"}, {NameRole, "name"}, {AvatarRole, "avatar"}, {ArchivedRole, "archived"},
        {TimeRole, "time"}, {SenderRole, "sender"}, {TextRole, "excerpt"}, {NetworkIconRole, "networkIcon"}, {NetworkColorRole, "networkColor"}};
}
