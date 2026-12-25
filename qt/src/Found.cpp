// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#include "Found.h"

#include "Conversation.h"
#include "Link.h"
#include "Log.h"
#include "Messages.h"
#include "Texts.h"

#include <algorithm>

Excerpt Excerpt::of(const QString &text, const QString &query, qsizetype before)
{
    const QString line = messages::oneLine(text), wanted = messages::oneLine(query);
    const qsizetype at = wanted.isEmpty() ? -1 : line.indexOf(wanted, 0, Qt::CaseInsensitive);
    if (at < 0)
        return {line};
    qsizetype from = std::max<qsizetype>(0, at - before);
    if (from > 0) {
        // From the start of a word where one is near, and never from the
        // middle of a sign.
        if (const qsizetype space = line.indexOf(QLatin1Char(' '), from); space >= 0 && space < at)
            from = space + 1;
        else if (line.at(from).isLowSurrogate())
            ++from;
    }
    const QString start = from > 0 ? QStringLiteral("…") : QString();
    return {start + line.mid(from), start.size() + at - from, wanted.size()};
}

QString Excerpt::styled() const
{
    if (from < 0)
        return line.toHtmlEscaped();
    return line.left(from).toHtmlEscaped() + QStringLiteral("<b>") + line.mid(from, length).toHtmlEscaped() + QStringLiteral("</b>")
        + line.mid(from + length).toHtmlEscaped();
}

Found::Found(Link *link, Conversation *chat, QObject *parent)
    : QAbstractListModel(parent)
    , link_(link)
    , chat_(chat)
{
    wait_.setSingleShot(true);
    connect(&wait_, &QTimer::timeout, this, &Found::more);
    connect(link, &Link::event, this, &Found::hear);
    connect(chat, &Conversation::opened, this, [this] { setQuery({}); });
    connect(chat, &Conversation::closed, this, [this] { setQuery({}); });
    connect(chat, &Conversation::renamed, this, [this](const ChatKey &, const ChatKey &now) {
        if (chat_->is(now))
            lookAgain();
    });
}

void Found::clear()
{
    beginResetModel();
    items_.clear();
    endResetModel();
}

void Found::setQuery(const QString &query)
{
    const QString wanted = query.trimmed();
    if (wanted == query_)
        return;
    query_ = wanted;
    ++turn_;
    back_ = {};
    clear();
    if (query_.isEmpty()) {
        wait_.stop();
        back_.end();
    } else {
        wait_.start(waitMs);
    }
    Q_EMIT queryChanged();
    Q_EMIT stateChanged();
}

// The conversation has another id, and what was found in it may have others
// too.
void Found::lookAgain()
{
    if (query_.isEmpty() || wait_.isActive())
        return;
    ++turn_;
    back_ = {};
    clear();
    more();
}

void Found::more()
{
    if (query_.isEmpty() || !chat_->isOpen() || wait_.isActive())
        return;
    const std::optional<Back::From> from = back_.ask();
    if (!from)
        return;
    Q_EMIT stateChanged();
    const QJsonObject request{{"method", "search_messages"}, {"account", chat_->account()}, {"chat", chat_->chat()}, {"query", query_},
        {"before", from->before ? QJsonValue(*from->before) : QJsonValue()}, {"before_id", from->before ? QJsonValue(from->id) : QJsonValue()},
        {"limit", Back::FOUND}};
    link_->request(request, this, [this, turn = turn_](const QJsonObject &answer, const QString &error) {
        if (turn != turn_)
            return;
        if (!error.isEmpty()) {
            qCWarning(LOG) << "[chat] searching:" << error;
            back_.failed();
            Q_EMIT toast(daemonText(error));
            Q_EMIT stateChanged();
            return;
        }
        const QJsonArray page = answer["messages"].toArray();
        if (!page.isEmpty()) {
            beginInsertRows({}, int(items_.size()), int(items_.size() + page.size()) - 1);
            for (const QJsonValue &message : page)
                items_.append(message.toObject());
            endInsertRows();
        }
        const QJsonValue last = page.isEmpty() ? QJsonValue() : page.last();
        back_.took(page.isEmpty() ? std::nullopt : std::optional(Back::From{last["ts"].toInteger(), last["id"].toString()}), answer["more"].toBool());
        Q_EMIT stateChanged();
        Q_EMIT paged();
    });
}

// What was found follows what becomes of it. Those that were deleted go, also
// one of which a line that says so is left.
void Found::hear(const QJsonObject &event)
{
    if (items_.isEmpty() || event["account"].toString() != chat_->account() || event["chat"].toString() != chat_->chat())
        return;
    const QString kind = event["event"].toString();
    if (kind == QLatin1String("message_removed"))
        take(event["message"].toString());
    if (kind != QLatin1String("messages"))
        return;
    const QJsonArray messages = event["messages"].toArray();
    for (const QJsonValue &value : messages) {
        const QJsonObject message = value.toObject();
        const QString id = message["id"].toString(), replaced = message["replaces"].toString();
        if (messages::kindOf(message) == QLatin1String("deleted")) {
            take(id);
            continue;
        }
        for (int row = 0; row < items_.size(); ++row) {
            const QString old = items_[row]["id"].toString();
            if (old != id && (replaced.isEmpty() || old != replaced))
                continue;
            items_[row] = message;
            Q_EMIT dataChanged(index(row), index(row));
        }
    }
}

void Found::take(const QString &message)
{
    for (int row = int(items_.size()) - 1; row >= 0; --row) {
        if (items_[row]["id"].toString() != message)
            continue;
        beginRemoveRows({}, row, row);
        items_.removeAt(row);
        endRemoveRows();
        Q_EMIT stateChanged();
    }
}

QVariant Found::data(const QModelIndex &index, int role) const
{
    if (!checkIndex(index, CheckIndexOption::IndexIsValid))
        return {};
    const QJsonObject &message = items_[index.row()];
    switch (role) {
    case MessageRole:
        return message["id"].toString();
    case WhoRole:
        return messages::senderOf(message);
    case WhenRole:
        return messages::stamp(message["ts"].toInteger());
    case TextRole: {
        const Excerpt excerpt = Excerpt::of(messages::bodyOf(message), query_);
        return excerpt.styled();
    }
    }
    return {};
}

QHash<int, QByteArray> Found::roleNames() const
{
    return {{MessageRole, "message"}, {WhoRole, "who"}, {WhenRole, "when"}, {TextRole, "excerpt"}};
}
