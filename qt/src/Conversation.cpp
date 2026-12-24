// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#include "Conversation.h"

#include "Accounts.h"
#include "Link.h"
#include "Log.h"
#include "Networks.h"
#include "Pictures.h"
#include "Texts.h"
#include "Transfers.h"

#include <QDateTime>
#include <QFileInfo>
#include <QImageReader>
#include <QLocale>
#include <QMimeDatabase>
#include <QTimer>
#include <QUrl>
#include <algorithm>

namespace {

// Lets the list settle before another page may be asked for.
constexpr int SETTLE_MS = 300;
// How far back a message is looked for, in pages.
constexpr int REACH_PAGES = 5;

// The roles that change with the file of a message.
const QList<int> FILE_ROLES{Conversation::ViewRole, Conversation::PercentRole, Conversation::NoteRole, Conversation::FileLineRole, Conversation::CaptionRole};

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
        return content["duration_ms"].isDouble() ? name + QStringLiteral(" · ") + media::clock(content["duration_ms"].toInteger()) : name;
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

// Whether the file of a message is here. The path it was once kept at says
// little: caches get emptied.
bool hasFile(const QJsonObject &message)
{
    const QString path = message["content"]["path"].toString();
    return !path.isEmpty() && QFileInfo(path).isFile();
}

} // namespace

Conversation::Conversation(Link *link, Accounts *accounts, ChatList *chats, Transfers *transfers, QObject *parent)
    : QAbstractListModel(parent)
    , link_(link)
    , accounts_(accounts)
    , transfers_(transfers)
{
    connect(transfers, &Transfers::changed, this, [this](const QString &account, const QString &chat, const QString &message) {
        if (key() == ChatKey(account, chat))
            changedAt(find(message), FILE_ROLES);
    });
    connect(transfers, &Transfers::replaced, this, [this] {
        Q_EMIT stoppableChanged();
        if (!items_.isEmpty())
            Q_EMIT dataChanged(index(0), index(int(items_.size()) - 1), FILE_ROLES);
    });
    connect(chats, &ChatList::updated, this, [this](const QJsonObject &chat) {
        if (isOpen() && chat["account"] == chat_["account"] && chat["id"] == chat_["id"]) {
            chat_ = chat;
            Q_EMIT headerChanged();
        }
    });
    connect(chats, &ChatList::removed, this, [this](const ChatKey &key) {
        if (isOpen() && key == this->key())
            close();
        drafts_.remove(key);
        unsent_.remove(key);
    });
    connect(accounts, &Accounts::changed, this, &Conversation::headerChanged);
    connect(link, &Link::event, this, [this](const QJsonObject &event) {
        // Files of any conversation were deleted.
        if (event["event"].toString() == QLatin1String("media_removed"))
            lookAgain();
        if (!isOpen() || event["account"] != chat_["account"] || event["chat"] != chat_["id"])
            return;
        if (opening_)
            early_.append(event);
        else
            apply(event);
    });
    rest_.setSingleShot(true);
    connect(&rest_, &QTimer::timeout, this, [this] {
        unsaid_.clear();
        setLoading(false);
        if (good_) {
            Q_EMIT paged(asked_);
            lookFor();
        } else if (again_)
            loadOlder(asked_);
    });
}

// What the daemon reports about the conversation on screen.
void Conversation::apply(const QJsonObject &event)
{
    const QString kind = event["event"].toString();
    if (kind == QLatin1String("messages")) {
        bool incoming = false;
        const QJsonArray messages = event["messages"].toArray();
        for (const QJsonValue &message : messages) {
            const qint64 time = message["ts"].toInteger();
            incoming |= !message["outgoing"].toBool();
            // One that lies beyond comes, as it is by then, with its page.
            if (!paging_.beyond(time) || find(message["id"].toString()) >= 0)
                put(message.toObject(), [time](const QList<qint64> &times) { return Paging::reportedRow(times, time); });
        }
        if (incoming)
            Q_EMIT received();
    } else if (kind == QLatin1String("message_removed")) {
        take(event["message"].toString());
    } else if (kind == QLatin1String("typing")) {
        typing_ = event["users"].toVariant().toStringList();
        Q_EMIT headerChanged();
    }
}

int Conversation::rowCount(const QModelIndex &parent) const
{
    return parent.isValid() ? 0 : int(items_.size());
}

QHash<int, QByteArray> Conversation::roleNames() const
{
    return {{IdRole, "message"}, {KindRole, "kind"}, {OutgoingRole, "outgoing"}, {BodyRole, "body"}, {SenderRole, "sender"}, {TimeRole, "time"},
        {DayRole, "day"}, {StatusRole, "status"}, {EditedRole, "edited"}, {ReactionsRole, "reactions"}, {QuotedRole, "quoted"},
        {QuoteWhoRole, "quoteWho"}, {QuoteWhatRole, "quoteWhat"}, {PathRole, "path"}, {ThumbnailRole, "thumbnail"}, {ViewRole, "fileState"},
        {PercentRole, "percent"}, {NoteRole, "note"}, {FileLineRole, "fileLine"}, {FileIconRole, "fileIcon"}, {DrawableRole, "drawable"},
        {AnimatedRole, "animated"}, {WidthRole, "pictureWidth"}, {HeightRole, "pictureHeight"}, {FileRole, "file"}, {LengthRole, "length"},
        {WaveformRole, "waveform"}, {CaptionRole, "caption"}, {WhoRole, "who"}, {UnheardRole, "unheard"}, {PlayedRole, "played"},
        {ProblemRole, "problem"}, {MenuRole, "hasMenu"}};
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
    case PathRole:
        return content["path"].toString();
    case ThumbnailRole:
        return content["thumbnail"].toString();
    case ViewRole:
        return stateOf(items_[row]).name();
    case PercentRole:
        return stateOf(items_[row]).percent();
    case NoteRole:
        return media::note(stateOf(items_[row]), content);
    case FileLineRole:
        return media::fileLine(stateOf(items_[row]), content);
    case FileIconRole:
        return media::fileIcon(content["mime"].toString());
    case DrawableRole:
        return items_[row].drawable;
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
    case LengthRole:
        return content["duration_ms"].toInteger();
    case WaveformRole:
        return content["waveform"].toVariant();
    case CaptionRole:
        return media::caption(stateOf(items_[row]), content);
    case WhoRole:
        return senderOf(m);
    case UnheardRole:
        // One that does not know would call every one unheard.
        return kindOf(m) == QLatin1String("voice") && !m["outgoing"].toBool() && !m["played"].toBool() && link_->has(QStringLiteral("played"));
    case PlayedRole:
        return m["played"].toBool();
    case ProblemRole:
        return m["outgoing"].toBool() && m["status"].toString() == QLatin1String("failed") ? daemonText(m["error"].toString()) : QString();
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
    // The networks ring one person, not a group.
    return isOpen() && chat_["kind"].toString() == QLatin1String("direct") && accounts_->find(account())["calls"].toBool();
}

bool Conversation::stoppable() const
{
    return transfers_->known();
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

QList<qint64> Conversation::times() const
{
    QList<qint64> out;
    out.reserve(items_.size());
    for (const Item &item : items_)
        out.append(item.time);
    return out;
}

Conversation::Item Conversation::itemOf(const QJsonObject &message)
{
    Item item;
    item.message = message;
    item.time = message["ts"].toInteger();
    item.here = hasFile(message);
    const QString kind = kindOf(message);
    if (kind != QLatin1String("image") && kind != QLatin1String("sticker") && kind != QLatin1String("video"))
        return item;
    const QJsonObject content = message["content"].toObject();
    const QString path = content["path"].toString(), preview = content["thumbnail"].toString();
    // What the message says of its size keeps the list still when it comes.
    item.size = {content["width"].toInt(), content["height"].toInt()};
    if (item.here && kind != QLatin1String("video")) {
        const QSize real = pictures::size(path);
        item.drawable = !real.isEmpty() || QImageReader(path).canRead();
        item.animated = pictures::isAnimated(path);
        if (!real.isEmpty())
            item.size = real;
    } else if (item.size.isEmpty() && !preview.isEmpty()) {
        item.size = pictures::size(preview);
    }
    return item;
}

// What there is to show of the media of a message. A daemon that knows
// transfers tells how a request goes; of any other, only the answer is known.
media::State Conversation::stateOf(const Item &item) const
{
    const QString id = item.message["id"].toString();
    media::State state = media::stateOf(transfers_->find(account(), chat(), id), item.message["content"].toObject(), item.here);
    if (state.coming() || state.view == media::View::Here)
        return state;
    if (asking_.contains(id))
        return {media::View::Waiting};
    if (state.view == media::View::NotHere && refused_.contains(id))
        return {media::View::Failed};
    return state;
}

// Files were deleted: what names one that is gone can be asked for again.
void Conversation::lookAgain()
{
    for (int row = 0; row < items_.size(); ++row) {
        if (hasFile(items_[row].message) == items_[row].here)
            continue;
        const qint64 time = items_[row].time;
        items_[row] = itemOf(items_[row].message);
        items_[row].time = time;
        changedAt(row);
    }
}

// Shows a message and returns its row. One that is loaded already changes
// where it is; a new one goes where `place` says, given the times of all.
int Conversation::put(const QJsonObject &message, const std::function<int(const QList<qint64> &)> &place)
{
    const QString id = message["id"].toString();
    Item item = itemOf(message);
    int row = find(id);
    if (row >= 0) {
        // A download can end with the very same message: only its file came.
        if (items_[row].message == message && items_[row].here == item.here)
            return row;
        refused_.remove(id);
        item.time = items_[row].time;
        items_[row] = item;
        changedAt(row);
    } else {
        row = place(times());
        beginInsertRows({}, row, row);
        items_.insert(row, item);
        endInsertRows();
        paging_.shown(item.time);
        // The one after it in time may no longer start the day.
        changedAt(row - 1, {DayRole});
    }
    if (item.here && expected_ == id) {
        expected_.clear();
        present(item, true);
    }
    // Replies already here can quote it now.
    for (int i = 0; i < items_.size(); ++i)
        if (items_.at(i).message["reply_to"].toString() == id)
            changedAt(i, {QuoteWhoRole, QuoteWhatRole});
    return row;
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

// A page of the store, oldest first.
void Conversation::page(const QJsonArray &messages)
{
    int previous = -1;
    for (const QJsonValue &message : messages) {
        const qint64 time = message["ts"].toInteger();
        previous = put(message.toObject(), [previous, time](const QList<qint64> &times) { return Paging::pageRow(times, previous, time); });
    }
}

QJsonObject Conversation::requestOf(const char *method) const
{
    return {{"method", QLatin1String(method)}, {"account", account()}, {"chat", chat()}};
}

// What is being written stays with its conversation.
void Conversation::leave()
{
    writing(false);
    sought_.clear();
    if (isOpen() && !draft_.trimmed().isEmpty())
        drafts_[key()] = {draft_, reply_, returned_};
    draft_.clear();
    reply_.clear();
    returned_.clear();
    returning_.clear();
    clear();
}

void Conversation::show(const QJsonObject &chat)
{
    leave();
    chat_ = chat;
    typing_.clear();
    const Draft draft = drafts_.take(key());
    draft_ = draft.text;
    reply_ = draft.reply;
    returned_ = draft.returned;
    Q_EMIT replyChanged();
    Q_EMIT chatChanged();
    Q_EMIT opened();
    Q_EMIT headerChanged();
    if (unsent_.contains(key()))
        giveBack(key(), unsent_.take(key()));
    loadNewest(false);
}

void Conversation::close()
{
    if (!isOpen())
        return;
    leave();
    chat_ = {};
    ++generation_;
    opening_ = false;
    rest_.stop();
    Q_EMIT replyChanged();
    Q_EMIT chatChanged();
    Q_EMIT closed();
    Q_EMIT headerChanged();
    setLoading(false);
}

void Conversation::reload()
{
    if (!isOpen())
        return;
    // Nobody says any more who is typing.
    typing_.clear();
    Q_EMIT headerChanged();
    loadNewest(true);
}

// Takes every message off the list.
void Conversation::clear()
{
    beginResetModel();
    items_.clear();
    endResetModel();
    asking_.clear();
    refused_.clear();
    expected_.clear();
    paging_ = {};
    failure_.clear();
}

// The newest messages of the store take the place of what is on the list. What
// the daemon reports until they are here is applied after them.
void Conversation::loadNewest(bool again)
{
    ++generation_;
    opening_ = true;
    early_.clear();
    rest_.stop();
    asked_ = false;
    unsaid_.clear();
    setLoading(true);
    QJsonObject request = requestOf("get_messages");
    request["before"] = QJsonValue::Null;
    request["limit"] = Paging::PAGE;
    link_->request(request, this, [this, again, generation = generation_](const QJsonObject &answer, const QString &error) {
        if (generation != generation_)
            return;
        const bool good = error.isEmpty();
        const QJsonArray messages = answer["messages"].toArray();
        if (good) {
            clear();
            paging_.storeAnswered(answer["more"].toBool());
            page(messages);
            if (again)
                Q_EMIT reloaded();
        } else {
            sought_.clear();
            Q_EMIT toast(daemonText(error));
        }
        opening_ = false;
        const auto early = std::exchange(early_, {});
        for (const QJsonObject &event : early)
            apply(event);
        setLoading(false);
        if (!good) {
            // An empty list cannot be scrolled to ask again.
            if (items_.isEmpty())
                QTimer::singleShot(paging_.failed(false).ms, this, [this, generation] {
                    if (generation == generation_)
                        loadOlder(false);
                });
        } else if (messages.size() < Paging::PAGE && !paging_.fromStore()) {
            // Little or nothing stored yet: ask the network right away.
            loadOlder(false);
        } else {
            Q_EMIT paged(false);
        }
        lookFor();
    });
}

void Conversation::loadOlder(bool asked)
{
    if (!isOpen() || !more())
        return;
    if (loading_) {
        if (asked && !asked_)
            takeOver();
        return;
    }
    asked_ = asked;
    // First from the daemon's store, then from the network.
    const bool fromStore = paging_.fromStore();
    QJsonObject request = requestOf(fromStore ? "get_messages" : "load_older");
    if (fromStore) {
        const auto loaded = std::count_if(items_.cbegin(), items_.cend(), [this](const Item &item) { return item.time == paging_.oldest(); });
        const Paging::Page page = paging_.next(loaded);
        request["before"] = page.before ? QJsonValue(*page.before) : QJsonValue();
        request["limit"] = page.limit;
    }
    setLoading(true);
    link_->request(request, this, [this, fromStore, generation = generation_](const QJsonObject &answer, const QString &error) {
        if (generation != generation_)
            return;
        if (!error.isEmpty()) {
            qCWarning(LOG) << "[chat] loading history:" << error;
            sought_.clear();
            const Paging::Rest pause = paging_.failed(asked_);
            if (asked_)
                complain(error);
            else
                unsaid_ = error;
            rest(pause.ms, false, pause.again);
            return;
        }
        if (fromStore) {
            paging_.storeAnswered(answer["more"].toBool());
            page(answer["messages"].toArray());
        } else {
            paging_.networkAnswered(answer["more"].toBool());
        }
        failure_.clear();
        rest(SETTLE_MS, true, false);
    });
}

void Conversation::reach(const QString &message)
{
    sought_ = message;
    pages_ = REACH_PAGES;
    lookFor();
}

void Conversation::lookFor()
{
    if (sought_.isEmpty())
        return;
    if (const int row = find(sought_); row >= 0) {
        Q_EMIT reached(row, std::exchange(sought_, {}));
    } else if (loading_) {
        // Whoever is loading looks again when that is done.
    } else if (paging_.fromStore() && pages_ > 0) {
        --pages_;
        loadOlder(true);
    } else {
        sought_.clear();
        Q_EMIT toast(text("That message is too far back to show here"));
    }
}

void Conversation::rest(int ms, bool good, bool again)
{
    good_ = good;
    again_ = again;
    rest_.start(ms);
}

// The user scrolls for older messages while the program asks for them by
// itself, or rests because that failed: from here on it is as if the user had
// asked. The rest is no longer than after a request of the user's, and what is
// asked for now is asked for when it ends.
void Conversation::takeOver()
{
    asked_ = true;
    if (unsaid_.isEmpty())
        return;
    complain(std::exchange(unsaid_, {}));
    const int rested = rest_.interval() - rest_.remainingTime();
    rest(std::max(0, Paging::restMs - rested), false, true);
}

void Conversation::complain(const QString &error)
{
    if (std::exchange(failure_, error) != error)
        Q_EMIT toast(daemonText(error));
}

void Conversation::writing(bool active)
{
    if (active == writing_ || !isOpen())
        return;
    writing_ = active;
    QJsonObject request = requestOf("typing");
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
    if (at >= 0)
        Q_EMIT replying();
}

void Conversation::deliver(const QJsonObject &request, const std::function<void(const QString &)> &refused)
{
    if (request["account"].toString() == account() && request["chat"].toString() == chat())
        Q_EMIT sent();
    link_->request(request, this, [refused](const QJsonObject &, const QString &error) {
        if (error.isEmpty())
            return;
        qCWarning(LOG) << "[chat] sending:" << error;
        refused(error);
    });
}

// In the order they were sent; they can be refused in another.
void Conversation::sort(QList<Unsent> &unsent)
{
    std::sort(unsent.begin(), unsent.end(), [](const Unsent &a, const Unsent &b) { return a.turn < b.turn; });
}

QString Conversation::textOf(const QList<Unsent> &unsent)
{
    QStringList out;
    for (const Unsent &one : unsent)
        out.append(one.body);
    return out.join(QLatin1Char('\n'));
}

QString Conversation::restored(const QString &written)
{
    QString since = written;
    if (!returned_.isEmpty()) {
        const QString before = textOf(returned_);
        if (written == before || written.startsWith(before + QLatin1Char('\n')))
            since.remove(0, before.size() + 1);
        else
            // Changed or sent again: what is left is the user's own text.
            returned_.clear();
    }
    returned_.append(std::exchange(returning_, {}));
    sort(returned_);
    const QString text = textOf(returned_);
    return since.trimmed().isEmpty() ? text : text + QLatin1Char('\n') + since;
}

void Conversation::sendText(const QString &body)
{
    const QString trimmed = body.trimmed();
    if (!isOpen() || trimmed.isEmpty())
        return;
    QJsonObject request = requestOf("send_text");
    request["body"] = trimmed;
    request["reply_to"] = reply_.isEmpty() ? QJsonValue() : QJsonValue(reply_["id"].toString());
    const Unsent unsent{++turn_, trimmed, reply_};
    // What was given back before is part of this one, if it was still there.
    returned_.clear();
    replyTo({});
    writing(false);
    deliver(request, [this, key = key(), unsent](const QString &error) {
        Q_EMIT toast(daemonText(error));
        giveBack(key, {unsent});
    });
}

// The daemon did not take these messages, so they exist nowhere else: they go
// back to where they were written.
void Conversation::giveBack(const ChatKey &key, const QList<Unsent> &unsent)
{
    if (!isOpen() || key != this->key()) {
        // That conversation was left meanwhile: they wait until it is opened.
        QList<Unsent> &waiting = unsent_[key];
        waiting.append(unsent);
        sort(waiting);
        return;
    }
    // Of several, the reply of the first.
    for (const Unsent &one : unsent) {
        if (reply_.isEmpty() && !one.reply.isEmpty()) {
            reply_ = one.reply;
            Q_EMIT replyChanged();
        }
    }
    returning_.append(unsent);
    Q_EMIT returned();
}

void Conversation::sendMedia(const ChatKey &to, const QJsonObject &media, const std::function<void()> &refused)
{
    deliver({{"method", "send_media"}, {"account", to.first}, {"chat", to.second}, {"media", media}}, [this, refused](const QString &) {
        Q_EMIT toast(text("Could not send the file"));
        if (refused)
            refused();
    });
}

void Conversation::sendRecording(const QString &account, const QString &chat, const QJsonObject &media)
{
    sendMedia({account, chat}, media, [=, this] { Q_EMIT recordingRefused(account, chat, media); });
}

void Conversation::sendFile(const QUrl &file, const QString &account, const QString &chat)
{
    const QString path = file.toLocalFile();
    if (path.isEmpty() || chat.isEmpty())
        return;
    const QString mime = QMimeDatabase().mimeTypeForFile(path).name();
    const QString family = mime.section(QLatin1Char('/'), 0, 0);
    const bool known = family == QLatin1String("image") || family == QLatin1String("video") || family == QLatin1String("audio");
    sendMedia({account, chat}, {{"kind", known ? family : QStringLiteral("file")}, {"path", path}, {"mime", mime}}, {});
}

void Conversation::sendSticker(const QString &sticker)
{
    if (!isOpen())
        return;
    QJsonObject request = requestOf("send_sticker");
    request["sticker"] = sticker;
    deliver(request, [this](const QString &) { Q_EMIT toast(text("Could not send the sticker")); });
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

void Conversation::touch(const QString &message)
{
    const int at = find(message);
    if (at < 0)
        return;
    // Whatever was to open is not what the user looks at now.
    expected_.clear();
    const media::State state = stateOf(items_[at]);
    if (state.coming()) {
        transfers_->cancel(account(), chat(), message);
    } else if (state.view == media::View::Here) {
        present(items_[at], false);
    } else {
        const QString kind = kindOf(items_[at].message);
        if (kind == QLatin1String("video") || kind == QLatin1String("file"))
            expected_ = message;
        ask(message, true);
    }
}

void Conversation::fetch(const QString &message)
{
    ask(message, false);
}

// `said`: why it does not come is told, too.
void Conversation::ask(const QString &message, bool said)
{
    if (asking_.contains(message))
        return;
    bring(key(), message, [this, said](const QString &error) {
        if (said && !error.isEmpty() && !media::isSilent(error))
            Q_EMIT toast(daemonText(error));
    });
}

void Conversation::bring(const ChatKey &of, const QString &message, const std::function<void(const QString &)> &done)
{
    if (key() == of) {
        asking_.insert(message);
        refused_.remove(message);
        changedAt(find(message), FILE_ROLES);
    }
    const QJsonObject request{{"method", "fetch_media"}, {"account", of.first}, {"chat", of.second}, {"message", message}};
    // On success the message comes back with its file.
    link_->request(request, this, [this, of, message, done](const QJsonObject &, const QString &error) {
        // The user stopped it.
        const bool stopped = error == QLatin1String("Cancelled");
        if (key() == of) {
            asking_.remove(message);
            if (!error.isEmpty() && !stopped)
                refused_.insert(message);
            if (!error.isEmpty() && expected_ == message)
                expected_.clear();
            changedAt(find(message), FILE_ROLES);
        }
        done(error);
    });
}

QList<QJsonObject> Conversation::since(const QString &message) const
{
    QList<QJsonObject> out;
    for (int row = find(message); row >= 0; --row)
        out.append(items_[row].message);
    return out;
}

void Conversation::use(const QString &message)
{
    use(key(), message);
}

void Conversation::use(const ChatKey &of, const QString &message)
{
    // An older daemon would download it again.
    if (transfers_->known())
        link_->send({{"method", "fetch_media"}, {"account", of.first}, {"chat", of.second}, {"message", message}});
}

// Opens what is here.
void Conversation::present(const Item &item, bool late)
{
    const QString kind = kindOf(item.message);
    if (kind == QLatin1String("video") || (kind == QLatin1String("image") && item.drawable)) {
        Q_EMIT viewerWanted(item.message["id"].toString(), late);
    } else if (kind == QLatin1String("file") || kind == QLatin1String("image")) {
        use(item.message["id"].toString());
        Q_EMIT fileWanted(item.message["content"]["path"].toString(), late);
    }
}

QVariantMap Conversation::about(const QString &message) const
{
    const int at = find(message);
    if (at < 0)
        return {};
    const QJsonObject &m = items_[at].message;
    const QString who = senderOf(m);
    return {{"who", who.isEmpty() ? name() : who},
        {"when", dayText(dayOf(m)) + QStringLiteral(", ") + QDateTime::fromMSecsSinceEpoch(m["ts"].toInteger()).toString(QStringLiteral("HH:mm"))},
        {"text", bodyOf(m)}};
}

void Conversation::react(const QString &message, const QString &emoji)
{
    QJsonObject request = requestOf("react");
    request["message"] = message;
    request["emoji"] = emoji;
    link_->send(request);
}

void Conversation::saveSticker(const QString &message, const QString &network)
{
    QJsonObject request = requestOf("save_sticker");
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
