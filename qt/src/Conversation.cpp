// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#include "Conversation.h"

#include "Accounts.h"
#include "Link.h"
#include "Log.h"
#include "Networks.h"
#include "Pictures.h"
#include "Texts.h"

#include <QDateTime>
#include <QLocale>
#include <QMimeDatabase>
#include <QTimer>
#include <QUrl>

namespace {

// Messages fetched from the store per page.
constexpr int PAGE = 40;

QString kindName(const QString &kind)
{
    if (kind == QLatin1String("image"))
        return text("Photo");
    if (kind == QLatin1String("video"))
        return text("Video");
    if (kind == QLatin1String("audio"))
        return text("Audio");
    if (kind == QLatin1String("voice"))
        return text("Voice message");
    if (kind == QLatin1String("sticker"))
        return text("Sticker");
    return text("File");
}

QString length(qint64 ms)
{
    return QStringLiteral("%1:%2").arg(ms / 60000).arg(ms / 1000 % 60, 2, 10, QLatin1Char('0'));
}

// What a message is to the interface: `text`, `deleted`, `unsupported`,
// `service`, or the kind of its media.
QString kindOf(const QJsonObject &message)
{
    const QJsonObject content = message["content"].toObject();
    const QString type = content["type"].toString();
    if (type == QLatin1String("media"))
        return content["kind"].toString();
    if (type == QLatin1String("notice") || type == QLatin1String("call"))
        return QStringLiteral("service");
    return type;
}

QString bodyOf(const QJsonObject &message)
{
    const QJsonObject content = message["content"].toObject();
    const QString type = content["type"].toString();
    if (type == QLatin1String("media"))
        return content["caption"].toString();
    if (type == QLatin1String("deleted"))
        return text("Message deleted");
    if (type == QLatin1String("unsupported"))
        return daemonText(content["description"].toString());
    if (type == QLatin1String("call")) {
        const bool video = content["video"].toBool();
        if (content["missed"].toBool())
            return video ? text("Missed video call") : text("Missed call");
        const QString name = video ? text("Video call") : text("Voice call");
        return content["duration_ms"].isDouble() ? name + QStringLiteral(" · ") + length(content["duration_ms"].toInteger()) : name;
    }
    return content["body"].toString();
}

QString senderOf(const QJsonObject &message)
{
    return message["outgoing"].toBool() ? text("You") : message["sender_name"].toString();
}

// Stands for a message when it is quoted.
QString summary(const QJsonObject &message)
{
    const QJsonObject content = message["content"].toObject();
    if (content["type"].toString() == QLatin1String("media") && content["caption"].toString().isEmpty())
        return kindName(content["kind"].toString());
    return bodyOf(message).section(QLatin1Char('\n'), 0, 0).left(160);
}

QDate dayOf(const QJsonObject &message)
{
    return QDateTime::fromMSecsSinceEpoch(message["ts"].toInteger()).date();
}

QString dayText(const QDate &day)
{
    const QDate today = QDate::currentDate();
    if (day == today)
        return text("Today");
    if (day == today.addDays(-1))
        return text("Yesterday");
    return QLocale().toString(day, QStringLiteral("d MMMM yyyy"));
}

// Pictures and voice messages are small and expected to be just there.
bool wantsDownload(const QJsonObject &message)
{
    static const QStringList kinds{QStringLiteral("image"), QStringLiteral("sticker"), QStringLiteral("voice")};
    return kinds.contains(kindOf(message)) && message["content"]["path"].toString().isEmpty();
}

} // namespace

Conversation::Conversation(Link *link, Accounts *accounts, ChatList *chats, QObject *parent)
    : QAbstractListModel(parent)
    , link_(link)
    , accounts_(accounts)
{
    connect(chats, &ChatList::updated, this, [this](const QJsonObject &chat) {
        if (isOpen() && chat["account"] == chat_["account"] && chat["id"] == chat_["id"]) {
            chat_ = chat;
            Q_EMIT headerChanged();
        }
    });
    connect(chats, &ChatList::removed, this, [this](const ChatKey &key) {
        if (isOpen() && key == this->key())
            close();
    });
    connect(accounts, &Accounts::changed, this, &Conversation::headerChanged);
    connect(link, &Link::event, this, [this](const QJsonObject &event) {
        if (!isOpen() || event["account"] != chat_["account"] || event["chat"] != chat_["id"])
            return;
        const QString kind = event["event"].toString();
        if (kind == QLatin1String("messages")) {
            bool incoming = false;
            const QJsonArray messages = event["messages"].toArray();
            for (const QJsonValue &message : messages) {
                put(message.toObject());
                incoming |= !message["outgoing"].toBool();
            }
            if (incoming)
                Q_EMIT received();
        } else if (kind == QLatin1String("message_removed")) {
            take(event["message"].toString());
        } else if (kind == QLatin1String("typing")) {
            typing_ = event["users"].toVariant().toStringList();
            Q_EMIT headerChanged();
        }
    });
}

int Conversation::rowCount(const QModelIndex &parent) const
{
    return parent.isValid() ? 0 : int(items_.size());
}

QHash<int, QByteArray> Conversation::roleNames() const
{
    return {{IdRole, "message"}, {KindRole, "kind"}, {OutgoingRole, "outgoing"}, {BodyRole, "body"}, {SenderRole, "sender"}, {TimeRole, "time"},
        {DayRole, "day"}, {StatusRole, "status"}, {EditedRole, "edited"}, {ReactionsRole, "reactions"}, {QuotedRole, "quoted"},
        {QuoteWhoRole, "quoteWho"}, {QuoteWhatRole, "quoteWhat"}, {PathRole, "path"}, {AnimatedRole, "animated"}, {WidthRole, "pictureWidth"},
        {HeightRole, "pictureHeight"}, {FileRole, "file"}, {FetchRole, "fetchText"}, {FetchingRole, "fetching"}, {LengthRole, "length"},
        {WaveformRole, "waveform"}, {MenuRole, "hasMenu"}};
}

QVariant Conversation::data(const QModelIndex &index, int role) const
{
    if (!checkIndex(index, CheckIndexOption::IndexIsValid))
        return {};
    const int row = index.row();
    const QJsonObject &m = items_[row].message;
    const QJsonObject content = m["content"].toObject();
    switch (role) {
    case IdRole:
        return m["id"].toString();
    case KindRole:
        return kindOf(m);
    case OutgoingRole:
        return m["outgoing"].toBool();
    case BodyRole:
        return bodyOf(m);
    case SenderRole:
        // Only groups need to say who speaks.
        return m["outgoing"].toBool() || chat_["kind"].toString() == QLatin1String("direct") ? QString() : m["sender_name"].toString();
    case TimeRole:
        return QDateTime::fromMSecsSinceEpoch(m["ts"].toInteger()).toString(QStringLiteral("HH:mm"));
    case DayRole:
        // The message that starts a day carries its name.
        return row + 1 == items_.size() || dayOf(items_[row + 1].message) != dayOf(m) ? dayText(dayOf(m)) : QString();
    case StatusRole:
        return m["outgoing"].toBool() ? m["status"].toString() : QString();
    case EditedRole:
        return m["edited"].toBool();
    case ReactionsRole:
        return m["reactions"].toVariant();
    case QuotedRole:
        return !m["reply_to"].toString().isEmpty();
    case QuoteWhoRole:
    case QuoteWhatRole: {
        const QString id = m["reply_to"].toString();
        const int at = id.isEmpty() ? -1 : find(id);
        if (at < 0)
            return role == QuoteWhoRole ? QString() : QStringLiteral("…");
        return role == QuoteWhoRole ? senderOf(items_[at].message) : summary(items_[at].message);
    }
    case PathRole: {
        // The small preview the protocol sent stands in until the download.
        const QString path = content["path"].toString();
        return path.isEmpty() ? content["thumbnail"].toString() : path;
    }
    case AnimatedRole:
        return items_[row].animated;
    case WidthRole:
        return items_[row].size.width();
    case HeightRole:
        return items_[row].size.height();
    case FileRole: {
        const QString name = content["file_name"].toString();
        return name.isEmpty() ? kindName(content["kind"].toString()) : name;
    }
    case FetchRole: {
        // Empty once the file is here.
        if (content["type"].toString() != QLatin1String("media") || !content["path"].toString().isEmpty())
            return QString();
        const QString name = content["file_name"].toString(), kind = content["kind"].toString();
        QString out = text("Download") + QStringLiteral(" · ") + (kind == QLatin1String("file") && !name.isEmpty() ? name : kindName(kind));
        if (content["size"].isDouble())
            out += QStringLiteral(" (%1)").arg(QLocale().formattedDataSize(content["size"].toInteger(), 1, QLocale::DataSizeSIFormat));
        return out;
    }
    case FetchingRole:
        return fetching_.contains(m["id"].toString());
    case LengthRole:
        return content["duration_ms"].toInteger();
    case WaveformRole:
        return content["waveform"].toVariant();
    case MenuRole:
        return kindOf(m) != QLatin1String("deleted") && kindOf(m) != QLatin1String("service") && !m["id"].toString().startsWith(QLatin1String("local-"));
    }
    return {};
}

QString Conversation::detail() const
{
    if (typing_.isEmpty())
        return chat_["network"].toString();
    if (typing_.size() == 1 && chat_["kind"].toString() != QLatin1String("direct"))
        return textWith("{} is typing…", typing_.first());
    return text("typing…");
}

bool Conversation::calls() const
{
    return isOpen() && accounts_->find(account())["calls"].toBool();
}

int Conversation::find(const QString &id) const
{
    for (int i = 0; i < items_.size(); ++i)
        if (items_[i].message["id"].toString() == id)
            return i;
    return -1;
}

void Conversation::changedAt(int row, const QList<int> &roles)
{
    if (row >= 0 && row < items_.size())
        Q_EMIT dataChanged(index(row), index(row), roles);
}

void Conversation::put(const QJsonObject &message)
{
    const QString id = message["id"].toString();
    if (wantsDownload(message) && !fetched_.contains(id)) {
        fetched_.insert(id);
        link_->send({{"method", "fetch_media"}, {"account", message["account"]}, {"chat", message["chat"]}, {"message", id}});
    }

    Item item{message, {}, false};
    const QString kind = kindOf(message);
    if (kind == QLatin1String("image") || kind == QLatin1String("sticker") || kind == QLatin1String("video")) {
        const QJsonObject content = message["content"].toObject();
        const QString full = content["path"].toString(), path = full.isEmpty() || kind == QLatin1String("video") ? content["thumbnail"].toString() : full;
        if (!path.isEmpty()) {
            item.size = pictures::size(path);
            item.animated = kind == QLatin1String("sticker") && pictures::isAnimated(path);
        }
    }

    if (const int at = find(id); at >= 0) {
        if (items_[at].message == message)
            return;
        fetching_.remove(id);
        items_[at] = item;
        changedAt(at);
    } else {
        // The newest first; of two with the same time, the last to arrive.
        const qint64 ts = message["ts"].toInteger();
        int row = 0;
        while (row < items_.size() && items_[row].message["ts"].toInteger() > ts)
            ++row;
        beginInsertRows({}, row, row);
        items_.insert(row, item);
        endInsertRows();
        // The one after it in time may no longer start the day.
        changedAt(row - 1, {DayRole});
    }
    // Replies already here can quote it now.
    for (int i = 0; i < items_.size(); ++i)
        if (items_[i].message["reply_to"].toString() == id)
            changedAt(i, {QuoteWhoRole, QuoteWhatRole});
}

void Conversation::take(const QString &id)
{
    const int at = find(id);
    if (at < 0)
        return;
    beginRemoveRows({}, at, at);
    items_.removeAt(at);
    endRemoveRows();
    changedAt(at - 1, {DayRole});
}

void Conversation::setLoading(bool loading)
{
    loading_ = loading;
    Q_EMIT loadingChanged();
}

void Conversation::page(const QJsonArray &messages)
{
    for (const QJsonValue &message : messages)
        put(message.toObject());
}

QJsonObject Conversation::about(const char *method) const
{
    return {{"method", QLatin1String(method)}, {"account", account()}, {"chat", chat()}};
}

void Conversation::show(const QJsonObject &chat)
{
    writing(false);
    beginResetModel();
    items_.clear();
    endResetModel();
    chat_ = chat;
    typing_.clear();
    fetched_.clear();
    fetching_.clear();
    storeMore_ = false;
    netMore_ = true;
    ++generation_;
    replyTo({});
    Q_EMIT opened();
    Q_EMIT headerChanged();
    setLoading(true);

    QJsonObject request = about("get_messages");
    request["before"] = QJsonValue::Null;
    request["limit"] = PAGE;
    link_->request(request, this, [this, generation = generation_](const QJsonObject &answer, const QString &error) {
        if (generation != generation_)
            return;
        if (!error.isEmpty())
            Q_EMIT toast(daemonText(error));
        const QJsonArray messages = answer["messages"].toArray();
        storeMore_ = answer["more"].toBool();
        page(messages);
        setLoading(false);
        // Little or nothing stored yet: ask the network right away.
        if (error.isEmpty() && messages.size() < PAGE && !storeMore_)
            loadOlder();
    });
}

void Conversation::close()
{
    if (!isOpen())
        return;
    writing(false);
    beginResetModel();
    items_.clear();
    endResetModel();
    chat_ = {};
    ++generation_;
    replyTo({});
    Q_EMIT opened();
    Q_EMIT headerChanged();
    setLoading(false);
}

void Conversation::loadOlder()
{
    if (!isOpen() || loading_ || !more())
        return;
    // First from the daemon's store, then from the network.
    const bool fromStore = storeMore_;
    QJsonObject request = about(fromStore ? "get_messages" : "load_older");
    if (fromStore) {
        request["before"] = items_.isEmpty() ? QJsonValue() : items_.last().message["ts"];
        request["limit"] = PAGE;
    }
    setLoading(true);
    link_->request(request, this, [this, fromStore, generation = generation_](const QJsonObject &answer, const QString &error) {
        if (generation != generation_)
            return;
        if (!error.isEmpty()) {
            qCWarning(LOG) << "[chat] loading history:" << error;
            storeMore_ = netMore_ = false;
        } else if (fromStore) {
            storeMore_ = answer["more"].toBool();
            page(answer["messages"].toArray());
        } else {
            // What the network gave is in the store now; its newest part
            // also arrives as an event.
            storeMore_ = netMore_ = answer["more"].toBool();
        }
        // Lets the list settle before another page may be asked for.
        QTimer::singleShot(300, this, [this, generation] {
            if (generation == generation_)
                setLoading(false);
        });
    });
}

void Conversation::writing(bool active)
{
    if (active == writing_ || !isOpen())
        return;
    writing_ = active;
    QJsonObject request = about("typing");
    request["active"] = active;
    link_->send(request);
}

void Conversation::replyTo(const QString &message)
{
    const int at = message.isEmpty() ? -1 : find(message);
    if (at < 0)
        reply_.clear();
    else
        reply_ = {{"id", message}, {"who", textWith("Replying to {}", senderOf(items_[at].message))}, {"what", summary(items_[at].message)}};
    Q_EMIT replyChanged();
}

void Conversation::deliver(const QJsonObject &request, const char *failure)
{
    Q_EMIT sent();
    link_->request(request, this, [this, failure](const QJsonObject &, const QString &error) {
        if (error.isEmpty())
            return;
        qCWarning(LOG) << "[chat] sending:" << error;
        Q_EMIT toast(failure ? text(QString::fromUtf8(failure)) : daemonText(error));
    });
}

void Conversation::sendText(const QString &body)
{
    const QString trimmed = body.trimmed();
    if (!isOpen() || trimmed.isEmpty())
        return;
    QJsonObject request = about("send_text");
    request["body"] = trimmed;
    request["reply_to"] = reply_.isEmpty() ? QJsonValue() : QJsonValue(reply_["id"].toString());
    replyTo({});
    writing(false);
    deliver(request, nullptr);
}

void Conversation::sendMedia(const QJsonObject &media)
{
    if (!isOpen())
        return;
    QJsonObject request = about("send_media");
    request["media"] = media;
    deliver(request, "Could not send the file");
}

void Conversation::sendFile(const QUrl &file)
{
    const QString path = file.toLocalFile();
    if (path.isEmpty())
        return;
    const QString mime = QMimeDatabase().mimeTypeForFile(path).name();
    const QString family = mime.section(QLatin1Char('/'), 0, 0);
    const bool known = family == QLatin1String("image") || family == QLatin1String("video") || family == QLatin1String("audio");
    sendMedia({{"kind", known ? family : QStringLiteral("file")}, {"path", path}, {"mime", mime}});
}

void Conversation::sendSticker(const QString &sticker)
{
    if (!isOpen())
        return;
    QJsonObject request = about("send_sticker");
    request["sticker"] = sticker;
    deliver(request, "Could not send the sticker");
}

void Conversation::call(bool video)
{
    if (!isOpen())
        return;
    const QJsonObject action{{"action", "start"}, {"chat", chat()}, {"video", video}};
    link_->request({{"method", "call"}, {"account", account()}, {"action", action}}, this, [this](const QJsonObject &, const QString &error) {
        if (!error.isEmpty())
            Q_EMIT toast(daemonText(error));
    });
}

void Conversation::fetch(const QString &message)
{
    if (fetching_.contains(message))
        return;
    fetching_.insert(message);
    changedAt(find(message), {FetchingRole});
    QJsonObject request = about("fetch_media");
    request["message"] = message;
    // On success the message comes back with its file.
    link_->request(request, this, [this, message](const QJsonObject &, const QString &error) {
        fetching_.remove(message);
        changedAt(find(message), {FetchingRole});
        if (!error.isEmpty())
            Q_EMIT toast(daemonText(error));
    });
}

void Conversation::react(const QString &message, const QString &emoji)
{
    QJsonObject request = about("react");
    request["message"] = message;
    request["emoji"] = emoji;
    link_->send(request);
}

void Conversation::saveSticker(const QString &message, const QString &network)
{
    QJsonObject request = about("save_sticker");
    request["message"] = message;
    request["network"] = network;
    link_->request(request, this, [this](const QJsonObject &, const QString &error) {
        if (!error.isEmpty())
            qCWarning(LOG) << "[chat] saving a sticker:" << error;
        Q_EMIT toast(error.isEmpty() ? text("Sticker saved") : text("Could not save the sticker"));
    });
}

QVariantMap Conversation::menuOf(const QString &message) const
{
    const int at = find(message);
    if (at < 0)
        return {};
    const QJsonObject &m = items_[at].message;
    const QString kind = kindOf(m), mime = m["content"]["mime"].toString();
    QString mine;
    const QJsonArray reactions = m["reactions"].toArray();
    for (const QJsonValue &r : reactions)
        if (r["mine"].toBool())
            mine = r["emoji"].toString();
    // A sticker can be kept, and a picture turned into one. Stickers in a
    // format that cannot be drawn here cannot be kept either.
    QVariantList keep;
    if (kind == QLatin1String("image") || (kind == QLatin1String("sticker") && (mime.isEmpty() || mime.startsWith(QLatin1String("image/"))))) {
        const QStringList linked = networks::linked(accounts_->raw());
        for (const QString &network : linked) {
            // A single network needs no name.
            const bool one = linked.size() == 1;
            keep.append(QVariantMap{{"network", network},
                {"title", one ? text("Save to stickers") : textWith("Save in {}", networks::nameFor(network, accounts_->raw()))},
                {"icon", one ? QStringLiteral("star") : networks::icon(network)}});
        }
    }
    return {{"text", kind == QLatin1String("unsupported") ? QString() : bodyOf(m)}, {"mine", mine}, {"keep", keep}};
}
