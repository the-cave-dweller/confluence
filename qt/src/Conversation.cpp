// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#include "Conversation.h"

#include "Accounts.h"
#include "Arrivals.h"
#include "Details.h"
#include "Link.h"
#include "Log.h"
#include "Messages.h"
#include "Networks.h"
#include "OneFile.h"
#include "Pictures.h"
#include "Texts.h"
#include "Transfers.h"

#include <QCoreApplication>
#include <QDateTime>
#include <QFileInfo>
#include <QImageReader>
#include <QPointer>
#include <QThreadPool>
#include <QUrl>
#include <algorithm>

using messages::bodyOf;
using messages::hasFile;
using messages::kindOf;
using messages::senderOf;
using messages::summary;

namespace {

// Lets the list settle before another page may be asked for. While a message is
// looked for nobody is reading.
constexpr int SETTLE_MS = 300;
constexpr int HUNT_SETTLE_MS = 50;
// How often the others are told that a voice message is being recorded.
constexpr int NOTICE_MS = 4000;
// How long a pending message that is gone stays for the one that came of it.
constexpr int HANDOVER_MS = 400;

// The roles that change with the file of a message.
const QList<int> FILE_ROLES{Conversation::ViewRole, Conversation::PercentRole, Conversation::NoteRole, Conversation::FileLineRole,
    Conversation::CaptionRole, Conversation::StoppableRole, Conversation::PartsRole};
const QList<int> QUOTE_ROLES{Conversation::QuoteWhoRole, Conversation::QuoteWhatRole, Conversation::QuotePictureRole, Conversation::QuoteLeadsRole, Conversation::QuoteColorRole};
// What the row of an album says of all of it, and all that changes with who
// shares a bubble.
const QList<int> ALBUM_ROLES = QList<int>{Conversation::BodyRole, Conversation::TimeRole, Conversation::StatusRole, Conversation::EditedRole,
    Conversation::ReactionsRole, Conversation::QuotedRole, Conversation::ProblemRole, Conversation::RetryRole, Conversation::WaitRole} + QUOTE_ROLES;
const QList<int> GROUP_ROLES = ALBUM_ROLES + QList<int>{Conversation::PartsRole, Conversation::JoinedRole, Conversation::NewsRole};
// What a bubble needs to know of each part of an album.
const QList<int> PART_ROLES{Conversation::IdRole, Conversation::KindRole, Conversation::OutgoingRole, Conversation::BodyRole, Conversation::SenderRole,
    Conversation::TimeRole, Conversation::StatusRole, Conversation::EditedRole, Conversation::PathRole, Conversation::ThumbnailRole, Conversation::ViewRole,
    Conversation::PercentRole, Conversation::NoteRole, Conversation::FileLineRole, Conversation::FileIconRole, Conversation::DrawableRole,
    Conversation::AnimatedRole, Conversation::WidthRole, Conversation::HeightRole, Conversation::FileRole, Conversation::LengthRole, Conversation::WaveformRole,
    Conversation::CaptionRole, Conversation::WhoRole, Conversation::UnheardRole, Conversation::PlayedRole, Conversation::RetryRole, Conversation::UploadRole,
    Conversation::StoppableRole, Conversation::QualityRole, Conversation::FaceRole};

// Whether a message is a picture to look at, as `Bubble.isPicture`: one that
// cannot be drawn is a file.
bool isPicture(const Conversation::Item &item)
{
    const QString kind = kindOf(item.message);
    return kind == QLatin1String("video") || (kind == QLatin1String("image") && item.drawable);
}

// Whether two messages are one, which got another id with its conversation.
bool isSame(const QJsonObject &a, const QJsonObject &b)
{
    const auto equal = [&](const char *what) { return a[QLatin1String(what)] == b[QLatin1String(what)]; };
    return a["ts"].toInteger() == b["ts"].toInteger() && a["order"].toInteger() == b["order"].toInteger() && equal("sender") && equal("content");
}

// The one of `messages` that another was before its conversation got another
// id; empty when it is not among them. What is in it may have changed since,
// as its file came: then its own id, or the number its network gave it, says
// that it is the one.
QJsonObject sameIn(const QList<QJsonObject> &messages, const QJsonObject &was)
{
    const auto isThere = [&was](const QJsonObject &one) {
        return one["ts"].toInteger() == was["ts"].toInteger() && one["order"].toInteger() == was["order"].toInteger() && one["sender"] == was["sender"];
    };
    const std::function<bool(const QJsonObject &)> ways[] = {
        [&](const QJsonObject &one) { return isThere(one) && one["id"] == was["id"]; },
        [&](const QJsonObject &one) { return isSame(one, was); },
        [&](const QJsonObject &one) { return isThere(one) && one["order"].toInteger() != 0; },
    };
    for (const auto &is : ways)
        if (const auto at = std::find_if(messages.begin(), messages.end(), is); at != messages.end())
            return *at;
    return {};
}

// Whether it was sent from here and is on its way.
bool isPending(const QJsonObject &message)
{
    return messages::isLocal(message) && !messages::isFailed(message);
}

// What is kept of a message that is replied to.
QVariantMap replyOf(const QJsonObject &message)
{
    if (message.isEmpty())
        return {};
    return {{"id", message["id"].toString()}, {"who", textWith("Replying to {}", senderOf(message))}, {"what", summary(message)}, {"message", message}};
}

// The message that is replied to, as it was last told of.
QJsonObject answeredBy(const QVariantMap &reply)
{
    return reply.value(QStringLiteral("message")).toJsonObject();
}

bool isSameText(const QJsonObject &message, const QString &written)
{
    return messages::isText(message) && bodyOf(message).trimmed() == written.trimmed();
}

} // namespace

Conversation::Conversation(Link *link, Accounts *accounts, ChatList *chats, Transfers *transfers, QObject *parent)
    : QAbstractListModel(parent)
    , link_(link)
    , accounts_(accounts)
    , chats_(chats)
    , transfers_(transfers)
{
    connect(transfers, &Transfers::changed, this, [this](const QString &account, const QString &chat, const QString &message) {
        if (key() == ChatKey(account, chat))
            toldOf(message);
    });
    connect(transfers, &Transfers::replaced, this, [this] {
        Q_EMIT stoppableChanged();
        if (!items_.isEmpty())
            Q_EMIT dataChanged(index(0), index(int(items_.size()) - 1), FILE_ROLES);
        Q_EMIT fileChanged({});
    });
    connect(chats, &ChatList::updated, this, [this](const QJsonObject &chat) {
        if (isOpen() && chat["account"] == chat_["account"] && chat["id"] == chat_["id"])
            heed(chat);
    });
    // One that is missing may have another id by now, which the daemon tells of
    // after the list.
    connect(chats, &ChatList::listed, this, [this] { QTimer::singleShot(ChatList::goneMs, this, &Conversation::dropLost); });
    connect(chats, &ChatList::renamed, this, &Conversation::follow);
    connect(chats, &ChatList::emptied, this, &Conversation::startOver);
    connect(chats, &ChatList::gone, this, [this](const ChatKey &key) {
        if (isOpen() && key == this->key())
            close();
        // What was written in it goes with it.
        forgetDraft(key);
    });
    connect(this, &Conversation::replyChanged, this, [this] { note(key()); });
    quiet_.setSingleShot(true);
    connect(&quiet_, &QTimer::timeout, this, &Conversation::writeDrafts);
    late_.setSingleShot(true);
    connect(&late_, &QTimer::timeout, this, &Conversation::say);
    connect(accounts, &Accounts::removed, this, [this](const QString &account) {
        if (isOpen() && account == this->account())
            close();
    });
    connect(accounts, &Accounts::changed, this, &Conversation::headerChanged);
    connect(link, &Link::greeted, this, &Conversation::previewsChanged);
    connect(link, &Link::upChanged, this, &Conversation::previewsChanged);
    connect(link, &Link::event, this, [this](const QJsonObject &event) {
        // Files of any conversation were deleted.
        if (event["event"].toString() == QLatin1String("media_removed"))
            lookAgain();
        if (!isOpen() || event["account"] != chat_["account"] || event["chat"] != chat_["id"]) {
            keepDrafts(event);
            return;
        }
        if (opening_)
            early_.append(event);
        else
            apply(event);
    });
    rest_.setSingleShot(true);
    connect(&rest_, &QTimer::timeout, this, [this] {
        setLoading(false);
        if (good_) {
            Q_EMIT paged(asked_);
            lookFor();
        } else if (again_)
            loadOlder(asked_);
    });
    countdown_.setInterval(1000);
    connect(&countdown_, &QTimer::timeout, this, &Conversation::count);
    midnight_.setSingleShot(true);
    connect(&midnight_, &QTimer::timeout, this, &Conversation::refreshDays);
    refreshDays();
    notice_.setInterval(NOTICE_MS);
    connect(&notice_, &QTimer::timeout, this, [this] {
        link_->send({{"method", "typing"}, {"account", recordingIn_.first}, {"chat", recordingIn_.second}, {"active", true}, {"voice", true}});
    });
}

// The daemon tells how the conversation on screen is by now.
void Conversation::heed(const QJsonObject &chat)
{
    const QString before = chat_["membership"].toString(QStringLiteral("member"));
    const bool wrote = writes();
    chat_ = chat;
    Q_EMIT headerChanged();
    if (writes() == wrote)
        return;
    // Nothing can be answered in it any more, or again.
    if (!items_.isEmpty())
        Q_EMIT dataChanged(index(0), index(int(items_.size()) - 1), {AnswerRole});
    say();
    if (before == QLatin1String("member")) {
        Q_EMIT left();
        // There is one less.
        askDetails();
    }
}

// A daemon from before `replaces` only says that a pending message is gone and
// that there is another one, in this order. The pending one that it was: the
// first of those that say the same.
QString Conversation::pendingOf(const QJsonObject &message) const
{
    if (link_->has(QStringLiteral("replaces")) || !message["outgoing"].toBool() || messages::isLocal(message) || find(message["id"].toString()) >= 0)
        return {};
    const auto it = std::find_if(items_.crbegin(), items_.crend(), [&message](const Item &one) { return isPending(one.message) && messages::sayTheSame(one.message, message); });
    return it == items_.crend() ? QString() : it->message["id"].toString();
}

// What the daemon reports about the conversation on screen. `live`: it happens
// in front of the user, and was not reported while the list was on its way.
void Conversation::apply(const QJsonObject &event, bool live)
{
    const QString kind = event["event"].toString();
    if (kind == QLatin1String("messages")) {
        bool incoming = false;
        // The first ones of an empty list may be its history.
        live = live && !(items_.isEmpty() && fetching_);
        QStringList added;
        const QJsonArray messages = event["messages"].toArray();
        for (const QJsonValue &told : messages) {
            QJsonObject message = told.toObject();
            if (const QString pending = pendingOf(message); !pending.isEmpty())
                message["replaces"] = pending;
            incoming |= !message["outgoing"].toBool();
            const QString id = message["id"].toString(), replaced = message["replaces"].toString();
            // One that lies beyond comes, as it is by then, with its page.
            if (paging_.beyond(message["ts"].toInteger()) && find(id) < 0 && (replaced.isEmpty() || find(replaced) < 0))
                refused_.remove(id);
            else if (put(message, {}))
                added.append(id);
            else if (added.removeOne(replaced))
                added.append(id);
        }
        markFurther();
        if (live) {
            QSet<int> fresh;
            for (const QString &id : std::as_const(added))
                fresh.insert(find(id));
            if (const arrivals::Seen seen = arrivals::of(fresh, [this](int row) { return runOf(row); }); seen.ends)
                Q_EMIT arrived(seen.rise);
        }
        if (incoming)
            Q_EMIT received();
        say();
    } else if (kind == QLatin1String("message_removed")) {
        const QString id = event["message"].toString();
        // One that leaves: what came of it is told next and takes its row.
        if (const int at = find(id); live && at >= 0 && !link_->has(QStringLiteral("replaces")) && isPending(items_.at(at).message)) {
            QTimer::singleShot(HANDOVER_MS, this, [this, event] { apply(event, false); });
            return;
        }
        if (const bool some = !items_.isEmpty(); take(id), some && items_.isEmpty()) {
            // The network would only bring again what was cleared. The store may
            // have older ones, and there is nothing to scroll to get them.
            fruitless_ = places::FRUITLESS;
            if (paging_.fromStore())
                loadOlder(false);
        }
        say();
        leaveEditOf(id);
        // There is nothing to answer any more.
        if (isAnswered(id))
            replyTo({});
    } else if (kind == QLatin1String("typing")) {
        typing_ = event["users"].toVariant().toStringList();
        Q_EMIT headerChanged();
    } else if (kind == QLatin1String("recording")) {
        recording_ = event["users"].toVariant().toStringList();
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
        {QuoteWhoRole, "quoteWho"}, {QuoteWhatRole, "quoteWhat"}, {QuotePictureRole, "quotePicture"}, {QuoteLeadsRole, "quoteLeads"},
        {PathRole, "path"}, {ThumbnailRole, "thumbnail"}, {ViewRole, "fileState"},
        {PercentRole, "percent"}, {NoteRole, "note"}, {FileLineRole, "fileLine"}, {FileIconRole, "fileIcon"}, {DrawableRole, "drawable"},
        {AnimatedRole, "animated"}, {WidthRole, "pictureWidth"}, {HeightRole, "pictureHeight"}, {FileRole, "file"}, {LengthRole, "length"},
        {WaveformRole, "waveform"}, {CaptionRole, "caption"}, {WhoRole, "who"}, {UnheardRole, "unheard"}, {PlayedRole, "played"},
        {ProblemRole, "problem"}, {RetryRole, "retry"}, {WaitRole, "waits"}, {UploadRole, "goesUp"}, {StoppableRole, "stoppable"},
        {QualityRole, "quality"}, {PartsRole, "parts"}, {JoinedRole, "joined"}, {NewsRole, "news"}, {MenuRole, "hasMenu"}, {AnswerRole, "answers"},
        {PlaceRole, "place"}, {FaceRole, "face"}, {SenderColorRole, "senderColor"}, {QuoteColorRole, "quoteColor"}, {OddRole, "odd"},
        {CardRole, "card"}};
}

QVariant Conversation::data(const QModelIndex &index, int role) const
{
    if (!checkIndex(index, CheckIndexOption::IndexIsValid))
        return {};
    const int row = index.row();
    if (role == DayRole) {
        // The message that starts a day carries its name.
        const QDate day = messages::dayOf(items_[row].place.time);
        return row + 1 == items_.size() || messages::dayOf(items_[row + 1].place.time) != day ? messages::dayText(day, today()) : QString();
    }
    if (role == NewsRole)
        return stripAt() == row;
    if (role == PlaceRole)
        return senders::name(placeOf(runOf(row)));
    if (role == OddRole) {
        if (!items_[row].message["outgoing"].toBool())
            return false;
        const album::Run run = runOf(row);
        const album::Run last = senders::lastOf(run, int(items_.size()), [this](int at) -> const QJsonObject & { return items_[at].message; }, stripAt());
        return last != run && senders::shows(placeOf(run), false, statusOf(run), statusOf(last)).mark;
    }
    if (!GROUP_ROLES.contains(role))
        return look(items_[row], role);
    const album::Run run = runOf(row);
    if (role == JoinedRole)
        return row != run.last;
    if (run.size() == 1 || row != run.last)
        return role == PartsRole ? QVariantList() : look(items_[row], role);
    if (role == PartsRole) {
        static const QHash<int, QByteArray> names = roleNames();
        QStringList own = captionsOf(run).own;
        QVariantList parts;
        for (int at = run.last; at >= run.first; --at) {
            QVariantMap part;
            for (const int one : PART_ROLES)
                part.insert(QString::fromLatin1(names[one]), look(items_[at], one));
            // The words that stand under it.
            part.insert(QStringLiteral("beneath"), isPicture(items_[at]) ? QString() : own.takeFirst());
            parts.append(part);
        }
        return parts;
    }
    if (role == BodyRole)
        return captionsOf(run).all;
    const QList<QJsonObject> parts = partsOf(run);
    if (role == RetryRole)
        return std::any_of(parts.begin(), parts.end(), [this](const QJsonObject &part) { return messages::canRetry(part, link_->has(QStringLiteral("resend"))); });
    Item whole;
    whole.message = album::together(parts);
    return role == ReactionsRole ? reactionsOf(whole.message["reactions"].toArray(), parts) : look(whole, role);
}

album::Run Conversation::runOf(int row) const
{
    return album::around(row, int(items_.size()), [this](int at) -> const QJsonObject & { return items_[at].message; });
}

QString Conversation::dayAt(int row) const
{
    return row < 0 || row >= items_.size() ? QString() : messages::dayText(messages::dayOf(items_[row].place.time), today());
}

void Conversation::refreshDays()
{
    const QDate now = today();
    if (std::exchange(told_, now) != now && !items_.isEmpty())
        Q_EMIT dataChanged(index(0), index(int(items_.size()) - 1), {DayRole});
    // A second later, for it may end a little early.
    midnight_.start(int(std::clamp<qint64>(QDateTime::currentDateTime().msecsTo(QDate::currentDate().addDays(1).startOfDay()), 0, 25 * 3600 * 1000)) + 1000);
}

int Conversation::stripAt() const
{
    return marked_.isEmpty() ? -1 : shownAt(marked_);
}

senders::Place Conversation::placeOf(const album::Run &run) const
{
    return senders::placeOf(run, int(items_.size()), [this](int at) -> const QJsonObject & { return items_[at].message; }, stripAt());
}

QString Conversation::statusOf(const album::Run &run) const
{
    return run.size() > 1 ? album::worst(partsOf(run)) : items_[run.last].message["status"].toString();
}

QList<QJsonObject> Conversation::partsOf(const album::Run &run) const
{
    QList<QJsonObject> parts;
    for (int at = run.last; at >= run.first; --at)
        parts.append(items_[at].message);
    return parts;
}

album::Captions Conversation::captionsOf(const album::Run &run) const
{
    QList<QJsonObject> pictures, files;
    for (int at = run.last; at >= run.first; --at)
        (isPicture(items_[at]) ? pictures : files).append(items_[at].message);
    return album::captions(pictures, files);
}

QVariantList Conversation::reactionsOf(const QJsonArray &reactions, const QList<QJsonObject> &parts)
{
    QVariantList out;
    for (const QJsonValue &one : reactions) {
        QVariantMap reaction = one.toObject().toVariantMap();
        // One of the network's own pictures may have been cleaned away.
        const QString picture = reaction.value(QStringLiteral("picture")).toString();
        reaction.insert(QStringLiteral("picture"), QFileInfo(picture).isFile() ? picture : QString());
        const QJsonObject of = album::reacted(parts, one["emoji"].toString());
        reaction.insert(QStringLiteral("of"), menu::canReact(of) ? of["id"].toString() : QString());
        out.append(reaction);
    }
    return out;
}

QString Conversation::senderNamed(const QString &name) const
{
    if (name.isEmpty())
        return {};
    for (const Item &item : items_)
        if (!item.message["outgoing"].toBool() && item.message["sender_name"].toString() == name)
            return item.message["sender"].toString();
    const QJsonArray members = details_["members"].toArray();
    for (const QJsonValue &member : members)
        if (!member["me"].toBool() && member["name"].toString() == name)
            return member["id"].toString();
    return {};
}

std::optional<QString> Conversation::quotedSender(const QJsonObject &message) const
{
    if (const int at = find(message["reply_to"].toString()); at >= 0) {
        const QJsonObject &quoted = items_[at].message;
        return quoted["outgoing"].toBool() ? std::nullopt : std::optional(quoted["sender"].toString());
    }
    const QString sender = senderNamed(message["reply"]["sender_name"].toString());
    return sender.isEmpty() ? std::nullopt : std::optional(sender);
}

QVariantMap Conversation::grid(int pictures, int width, int own) const
{
    const QList<album::Cell> cells = album::layout(pictures, width, own);
    const int height = album::height(cells);
    QVariantList out;
    for (const album::Cell &cell : cells)
        out.append(QVariantMap{{"x", cell.x}, {"y", cell.y}, {"w", cell.w}, {"h", cell.h}, {"more", cell.more}, {"corners", album::corners(cell, width, height)}});
    return {{"height", height}, {"cells", out}};
}

QVariant Conversation::look(const Item &item, int role) const
{
    const QJsonObject &m = item.message;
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
        return messages::clock(m["ts"].toInteger());
    case StatusRole:
        return m["outgoing"].toBool() ? m["status"].toString() : QString();
    case EditedRole:
        return m["edited"].toBool();
    case ReactionsRole:
        return reactionsOf(m["reactions"].toArray(), {m});
    case QuotedRole:
        return !m["reply_to"].toString().isEmpty();
    case QuoteWhoRole:
    case QuoteWhatRole:
    case QuotePictureRole:
    case QuoteLeadsRole: {
        const QString id = m["reply_to"].toString();
        if (id.isEmpty())
            return QString();
        const int at = find(id);
        const messages::Quote quote = messages::quoteOf(m, at < 0 ? nullptr : &items_[at].message);
        return role == QuoteWhoRole ? quote.who : role == QuoteWhatRole ? quote.what
            : role == QuotePictureRole ? quote.picture : quote.leads ? id : QString();
    }
    case PathRole:
        return content["path"].toString();
    case ThumbnailRole:
        return content["thumbnail"].toString();
    case ViewRole:
        return stateOf(item).name();
    case PercentRole:
        return stateOf(item).percent();
    case NoteRole:
        return media::note(stateOf(item), content);
    case FileLineRole:
        return media::fileLine(stateOf(item), content);
    case FileIconRole:
        return media::fileIcon(content["mime"].toString());
    case DrawableRole:
        return item.drawable;
    case AnimatedRole:
        return item.animated;
    case WidthRole:
        return item.size.width();
    case HeightRole:
        return item.size.height();
    case FileRole: {
        const QString name = content["file_name"].toString();
        return name.isEmpty() ? messages::kindName(content["kind"].toString()) : name;
    }
    case LengthRole:
        return content["duration_ms"].toInteger();
    case WaveformRole:
        return content["waveform"].toVariant();
    case CaptionRole:
        return media::caption(stateOf(item), content);
    case WhoRole:
        return senderOf(m);
    case UnheardRole:
        // One that does not know would call every one unheard.
        return kindOf(m) == QLatin1String("voice") && !m["outgoing"].toBool() && !m["played"].toBool() && link_->has(QStringLiteral("played"));
    case PlayedRole:
        return m["played"].toBool();
    case ProblemRole:
        return messages::isFailed(m) ? daemonText(m["error"].toString()) : QString();
    case RetryRole:
        return messages::canRetry(m, link_->has(QStringLiteral("resend")));
    case WaitRole:
        return messages::waitText(m, QDateTime::currentMSecsSinceEpoch());
    case UploadRole:
        return media::goesUp(m);
    case StoppableRole: {
        const media::State state = stateOf(item);
        return state.coming() && state.stoppable && stoppable();
    }
    case QualityRole:
        return content["quality"].toString();
    case MenuRole:
        return kindOf(m) != QLatin1String("deleted") && kindOf(m) != QLatin1String("service");
    case AnswerRole:
        return answers() && menu::canReply(m);
    case FaceRole:
        return m["outgoing"].toBool() ? QString() : faces_.value(m["sender"].toString());
    case SenderColorRole:
        return m["outgoing"].toBool() ? -1 : senders::colorOf(m["sender"].toString());
    case QuoteColorRole: {
        const std::optional<QString> sender = m["reply_to"].toString().isEmpty() ? std::nullopt : quotedSender(m);
        return sender ? senders::colorOf(*sender) : -1;
    }
    case CardRole:
        if (const Card *card = previews_.cardOf(m))
            return QVariantMap{{"link", Previews::linkOf(m)}, {"site", card->site}, {"title", card->title}, {"description", card->description},
                {"picture", QFileInfo(card->picture).isFile() ? card->picture : QString()}, {"width", card->size.width()}, {"height", card->size.height()}};
        return {};
    }
    return {};
}

head::Status Conversation::status() const
{
    if (!isOpen())
        return {};
    const QString doing = messages::activityText(typing_, recording_, chat_["kind"].toString() != QLatin1String("direct"));
    return head::status(doing, chat_, accounts_->raw(), details_);
}

void Conversation::askDetails()
{
    if (!isOpen() || !details::offered(accounts_->find(account()), [this](const QString &feature) { return link_->has(feature); }))
        return;
    link_->request(requestOf("chat_details"), this, [this, of = key(), inquiry = ++inquiry_](const QJsonObject &answer, const QString &error) {
        if (!error.isEmpty())
            qCInfo(LOG) << "[chat] asking who is there:" << error;
        if (inquiry != inquiry_ || !is(of))
            return;
        if (error.isEmpty()) {
            setDetails(answer["details"].toObject());
            Q_EMIT headerChanged();
            Q_EMIT detailsChanged();
        } else if (details_.isEmpty()) {
            Q_EMIT detailsFailed(error);
        }
    });
}

void Conversation::setDetails(const QJsonObject &details)
{
    details_ = details;
    faces_.clear();
    const QJsonArray members = details["members"].toArray();
    for (const QJsonValue &member : members)
        if (const QString face = member["avatar"].toString(); !face.isEmpty())
            faces_.insert(member["id"].toString(), face);
    // Who somebody is that is quoted may only be known now.
    if (!items_.isEmpty())
        Q_EMIT dataChanged(index(0), index(int(items_.size()) - 1), {FaceRole, QuoteColorRole, PartsRole});
}

bool Conversation::previews() const
{
    return previews_.areWanted() && link_->has(QStringLiteral("link_previews"));
}

void Conversation::wantPreviews(bool wanted)
{
    if (!previews_.want(wanted))
        return;
    for (int row = 0; row < items_.size(); ++row)
        if (previews_.known(items_[row].message))
            changedAt(row, {CardRole});
    Q_EMIT previewsChanged();
}

void Conversation::seen(const QStringList &messages)
{
    if (!previews())
        return;
    QList<QJsonObject> all;
    for (const QString &id : messages)
        if (const int at = find(id); at >= 0)
            all.append(items_[at].message);
    const QStringList links = previews_.ask(all);
    for (const QString &link : links)
        link_->request({{"method", "link_preview"}, {"url", link}}, this, [this, link](const QJsonObject &answer, const QString &error) {
            if (!error.isEmpty())
                qCInfo(LOG) << "[chat] asking what a link looks like:" << error;
            else if (answer["preview"].isObject())
                cameOf(link, answer["preview"].toObject());
        });
}

// What the daemon found out of a link.
void Conversation::cameOf(const QString &link, const QJsonObject &preview)
{
    const auto line = [&preview](const char *what) { return messages::oneLine(preview[QLatin1String(what)].toString()); };
    Card card{line("site"), line("title"), line("description"), preview["image"].toString(), {}};
    // Its size is known before it is shown, so that nothing moves twice.
    card.size = card.picture.isEmpty() ? QSize() : pictures::size(card.picture);
    if (card.size.isEmpty())
        card.picture.clear();
    if (!previews_.came(link, card))
        return;
    for (int row = 0; row < items_.size(); ++row)
        if (Previews::linkOf(items_[row].message) == link)
            changedAt(row, {CardRole});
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

bool Conversation::searchable() const
{
    return link_->has(QStringLiteral("search"));
}

bool Conversation::keepable() const
{
    return link_->has(QStringLiteral("storage"));
}

QVariantMap Conversation::bar() const
{
    const QJsonObject about = editing_ ? editing_->message : answeredBy(reply_);
    if (!editing_ && reply_.isEmpty())
        return {};
    const messages::Quote quote = messages::quoteOf({}, &about);
    return {{"who", editing_ ? text("Editing") : reply_["who"]}, {"what", quote.what}, {"picture", quote.picture},
        {"color", about["outgoing"].toBool() ? -1 : senders::colorOf(about["sender"].toString())}};
}

QJsonObject Conversation::features(const QString &account) const
{
    return accounts_->find(account)["features"].toObject();
}

int Conversation::find(const QString &id) const
{
    for (int i = 0; i < items_.size(); ++i)
        if (items_[i].message["id"].toString() == id)
            return i;
    return -1;
}

int Conversation::shownAt(const QString &id) const
{
    const int at = find(id);
    return at < 0 ? -1 : runOf(at).last;
}

int Conversation::now(const QString &id) const
{
    if (const int at = find(id); at >= 0 || id.isEmpty())
        return at;
    for (int i = 0; i < items_.size(); ++i)
        if (items_[i].message["replaces"].toString() == id)
            return i;
    return -1;
}

QString Conversation::nameNow(const QString &id) const
{
    const int at = now(id);
    return at < 0 ? id : items_[at].message["id"].toString();
}

void Conversation::changedAt(int row, const QList<int> &roles)
{
    if (row < 0 || row >= items_.size())
        return;
    Q_EMIT dataChanged(index(row), index(row), roles);
    // What the bubble of an album says is in the row of its first part.
    if (const album::Run run = runOf(row); run.size() > 1)
        Q_EMIT dataChanged(index(run.last), index(run.last), GROUP_ROLES);
}

void Conversation::regroup(int row)
{
    for (int at = std::max(0, row - 1); at <= row + 1 && at < items_.size(); ++at) {
        if (items_.at(at).message["album"].toString().isEmpty())
            continue;
        const album::Run run = runOf(at);
        Q_EMIT dataChanged(index(run.first), index(run.last), GROUP_ROLES);
        at = run.last;
    }
    placeAgain(row);
}

void Conversation::placeAgain(int row)
{
    if (items_.isEmpty())
        return;
    const int end = int(items_.size()) - 1;
    const int from = runOf(std::clamp(row - 1, 0, end)).first;
    int to = runOf(std::clamp(row + 1, 0, end)).last;
    // What the others of its group say depends on what became of the last one.
    while (to < end && senders::goesOn(items_.at(to + 1).message, items_.at(to).message))
        ++to;
    Q_EMIT dataChanged(index(from), index(to), {PlaceRole, OddRole});
}

// How it stands with the file of a message changed.
void Conversation::toldOf(const QString &message)
{
    changedAt(find(message), FILE_ROLES);
    Q_EMIT fileChanged(message);
}

// A second of those that messages wait for has passed.
void Conversation::count()
{
    bool more = false;
    const qint64 now = QDateTime::currentMSecsSinceEpoch();
    for (int row = 0; row < items_.size(); ++row) {
        const auto wait = messages::waitOf(items_[row].message, now);
        if (!wait || wait->what != messages::Wait::Seconds)
            continue;
        changedAt(row, {WaitRole});
        // The daemon says when it has left; until then the line stays.
        more |= wait->seconds > 0;
    }
    if (!more)
        countdown_.stop();
}

Conversation::Item Conversation::itemOf(const QJsonObject &message)
{
    Item item;
    item.message = message;
    item.place = {message["ts"].toInteger(), message["order"].toInteger()};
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
    if (media::goesUp(item.message))
        return media::uploadOf(transfers_->find(account(), chat(), id), features(account())["upload_progress"].toBool());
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
        items_[row] = itemOf(items_[row].message);
        changedAt(row);
    }
}

// Shows a message. One that is loaded already changes where it is, unless its
// time is another by now; one that was sent takes the row of the pending one.
// Returns whether there is a row more.
bool Conversation::put(const QJsonObject &message, const rows::Way &way)
{
    const QString id = message["id"].toString();
    const Item item = itemOf(message);
    QList<rows::Row> loaded;
    loaded.reserve(items_.size());
    for (const Item &one : std::as_const(items_))
        loaded.append({one.message["id"].toString(), one.place});
    const rows::Put put = rows::put(loaded, id, item.place, message["replaces"].toString(), way);
    QString before = id;
    if (put.what == rows::Put::New) {
        beginInsertRows({}, put.to, put.to);
        items_.insert(put.to, item);
        endInsertRows();
        fruitless_ = 0;
        // The one after it in time may no longer start the day.
        changedAt(put.to - 1, {DayRole});
        regroup(put.to);
        if (put.to == 0 && !way.paged && places::isReceived(message) && item.place.time > known_) {
            // Those that are to be marked are counted from the end.
            if (unread_ > 0 && marked_.isEmpty())
                ++unread_;
            Q_EMIT came();
        }
    } else {
        const Item &old = items_.at(put.from);
        // A download can end with the very same message: only its file came.
        if (old.message == message && old.here == item.here)
            return false;
        before = old.message["id"].toString();
        const bool moved = old.place != item.place;
        refused_.remove(id);
        // The one whose file is on its way may have been sent meanwhile.
        if (before != id && asking_.remove(before))
            asking_.insert(id);
        if (put.what == rows::Put::Moves) {
            beginMoveRows({}, put.from, put.from, {}, put.to > put.from ? put.to + 1 : put.to);
            items_.move(put.from, put.to);
            endMoveRows();
        }
        items_[put.to] = item;
        changedAt(put.to);
        regroup(put.to);
        if (put.what == rows::Put::Moves)
            regroup(put.from);
        if (moved)
            for (int row = std::min(put.from, put.to) - 1; row <= std::max(put.from, put.to); ++row)
                changedAt(row, {DayRole});
    }
    paging_.reaches(items_.last().place.time);
    if (before != id) {
        // As may the one that is looked for, or opens when it comes.
        if (expected_ == before)
            expected_ = id;
        if (hunt_.id() == before)
            hunt_ = Hunt(id);
        if (marked_ == before && !marked_.isEmpty())
            marked_ = id;
    }
    if (item.here && expected_ == id) {
        expected_.clear();
        present(item, true);
    }
    // Whether it is what is kept of a message. One that was not on the list may
    // only be called what another was in the conversation before.
    const auto isIt = [&](const QJsonObject &kept) {
        const QString name = kept["id"].toString();
        return !name.isEmpty() && (name == id || name == before) && (put.what != rows::Put::New || kept["chat"] == message["chat"]);
    };
    if (isIt(answeredBy(reply_))) {
        if (kindOf(message) == QLatin1String("deleted")) {
            // Only a line is left of it: there is nothing to answer.
            replyTo({});
        } else if (answeredBy(reply_) != message) {
            reply_ = replyOf(message);
            Q_EMIT replyChanged();
        }
    }
    // Replies already here can quote it now. Of others it may tell who that is
    // that they quote.
    const QString who = message["outgoing"].toBool() ? QString() : message["sender_name"].toString();
    for (int i = 0; i < items_.size(); ++i) {
        const QJsonObject &one = items_.at(i).message;
        const QString answered = one["reply_to"].toString();
        if (answered.isEmpty())
            continue;
        if (answered == id || answered == before)
            changedAt(i, QUOTE_ROLES);
        else if (!who.isEmpty() && one["reply"]["sender_name"].toString() == who)
            changedAt(i, {QuoteColorRole});
    }
    if (const auto wait = messages::waitOf(message, QDateTime::currentMSecsSinceEpoch()); wait && wait->seconds > 0 && !countdown_.isActive())
        countdown_.start();
    if (editing_ && isIt(editing_->message)) {
        if (messages::isText(message))
            editing_->message = message;
        else
            leaveEditOf(editing_->message["id"].toString());
    }
    return put.what == rows::Put::New;
}

void Conversation::take(const QString &id)
{
    const int at = find(id);
    if (at < 0)
        return;
    beginRemoveRows({}, at, at);
    items_.removeAt(at);
    endRemoveRows();
    if (marked_ == id) {
        // The next one is the first new one now.
        marked_.clear();
        for (int row = at; row-- > 0 && marked_.isEmpty();)
            if (places::isReceived(items_.at(row).message))
                setMark(items_.at(row).message["id"].toString());
    }
    changedAt(at - 1, {DayRole});
    regroup(at);
    paging_.reaches(items_.isEmpty() ? std::nullopt : std::optional(items_.last().place.time));
    for (int i = 0; i < items_.size(); ++i)
        if (items_.at(i).message["reply_to"].toString() == id)
            changedAt(i, QUOTE_ROLES);
}

void Conversation::setLoading(bool loading)
{
    loading_ = loading;
    Q_EMIT loadingChanged();
}

// A page of the store, oldest first.
void Conversation::page(const QJsonArray &messages)
{
    if (!messages.isEmpty())
        known_ = 0;
    QString previous;
    for (const QJsonValue &message : messages) {
        put(message.toObject(), {true, previous});
        previous = message["id"].toString();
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
    endHunt();
    if (isOpen() && editing_)
        drafts_[key()] = {editing_->before, {}, returned_, editing_->message, draft_};
    else if (isOpen() && (!draft_.trimmed().isEmpty() || !reply_.isEmpty()))
        drafts_[key()] = {draft_, reply_, returned_, {}, {}};
    draft_.clear();
    reply_.clear();
    editing_.reset();
    returned_.clear();
    returning_.clear();
    details_ = {};
    faces_.clear();
    ++inquiry_;
    marked_.clear();
    unread_ = fruitless_ = 0;
    // The next one has waited for nothing yet.
    fetching_ = failed_ = behind_ = waiting_ = false;
    late_.stop();
    clear();
}

void Conversation::show(const QJsonObject &chat)
{
    const ChatKey left = key();
    leave();
    chat_ = chat;
    // Before the daemon is told that they are read.
    unread_ = chat["unread"].toInt();
    known_ = chat["last_ts"].toInteger();
    typing_.clear();
    recording_.clear();
    const Draft draft = drafts_.take(key());
    draft_ = draft.text;
    if (!draft.edit.isEmpty()) {
        editing_ = Editing{draft.edit, draft.text};
        draft_ = draft.edited;
    }
    reply_ = draft.reply;
    returned_ = draft.returned;
    Q_EMIT replyChanged();
    Q_EMIT chatChanged();
    Q_EMIT opened();
    Q_EMIT headerChanged();
    if (unsent_.contains(key()))
        giveBack(key(), unsent_.take(key()));
    note(left);
    note(key());
    writeDrafts();
    loadNewest(Load::Open);
    askDetails();
}

// It stays on screen, with what is being written, answered, changed and
// recorded in it.
void Conversation::follow(const ChatKey &old, const ChatKey &now)
{
    if (recordingIn_ == old)
        recordingIn_ = now;
    transfers_->renamed(old, now);
    moveDraft(old, now);
    const bool here = isOpen() && (key() == old || key() == now);
    if (here) {
        chat_ = chats_->find(now);
        Q_EMIT chatChanged();
        Q_EMIT headerChanged();
    }
    Q_EMIT renamed(old, now);
    note(old);
    note(now);
    if (!here) {
        seek(now);
        bringAgain();
        return;
    }
    // The one that was not on screen had words of its own, which would never be
    // seen again.
    Draft left = drafts_.take(now);
    QList<Unsent> unsent = unsent_.take(now);
    if (editing_)
        freeEdit(now, left);
    if (!left.text.trimmed().isEmpty())
        unsent.append({++turn_, left.text, left.reply});
    if (!unsent.isEmpty())
        giveBack(now, unsent);
    if (reply_.isEmpty() && !editing_ && !left.reply.isEmpty()) {
        reply_ = left.reply;
        Q_EMIT replyChanged();
    }
    if (!left.edit.isEmpty())
        startEdit(left.edit, left.edited);
    loadNewest(opening_ || items_.isEmpty() ? Load::Open : Load::Follow);
}

// Of two that are one now, what was written in both.
void Conversation::moveDraft(const ChatKey &old, const ChatKey &now)
{
    if (const QList<Unsent> unsent = unsent_.take(old); !unsent.isEmpty()) {
        QList<Unsent> &there = unsent_[now];
        there.append(unsent);
        sort(there);
    }
    if (!drafts_.contains(old))
        return;
    Draft left = drafts_.take(old);
    if (!drafts_.contains(now)) {
        drafts_[now] = left;
        return;
    }
    Draft there = drafts_.take(now);
    if (!there.edit.isEmpty())
        freeEdit(now, left);
    else
        there.edit = left.edit, there.edited = left.edited;
    if (there.reply.isEmpty())
        there.reply = left.reply;
    if (there.text.trimmed().isEmpty()) {
        there.text = left.text;
        there.returned = left.returned;
    } else if (!left.text.trimmed().isEmpty()) {
        there.text = left.text + QLatin1Char('\n') + there.text;
        there.returned = left.returned;
    }
    drafts_[now] = there;
}

void Conversation::close()
{
    if (!isOpen())
        return;
    const ChatKey left = key();
    leave();
    chat_ = {};
    ++generation_;
    opening_ = fetching_ = false;
    rest_.stop();
    Q_EMIT replyChanged();
    Q_EMIT chatChanged();
    Q_EMIT closed();
    Q_EMIT headerChanged();
    setLoading(false);
    say();
    note(left);
    writeDrafts();
    bringAgain();
}

void Conversation::reload()
{
    if (!isOpen())
        return;
    // Nobody says any more who is typing.
    typing_.clear();
    recording_.clear();
    Q_EMIT headerChanged();
    loadNewest(Load::Again);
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
    countdown_.stop();
}

// The newest messages of the store take the place of what is on the list. What
// the daemon reports until they are here is applied after them. Those that are
// there already stay where they are when they only follow their conversation.
void Conversation::loadNewest(Load why)
{
    ++generation_;
    opening_ = true;
    early_.clear();
    rest_.stop();
    asked_ = false;
    fetching_ = true;
    setLoading(true);
    say();
    if (why == Load::Follow) {
        mergeNext({{}, {}, int(items_.size()) + Hunt::PAGES * Paging::PAGE});
        return;
    }
    QJsonObject request = requestOf("get_messages");
    request["before"] = QJsonValue::Null;
    request["limit"] = places::firstPage(unread_);
    link_->request(request, this, [this, why, generation = generation_](const QJsonObject &answer, const QString &error) {
        if (generation != generation_)
            return;
        const QJsonArray messages = answer["messages"].toArray();
        if (error.isEmpty()) {
            clear();
            paging_.storeAnswered(answer["more"].toBool());
            page(messages);
            if (why == Load::Again)
                Q_EMIT reloaded();
            const bool first = why == Load::Open && marked_.isEmpty();
            if (markNew() && first && !hunting())
                Q_EMIT newsFound(shownAt(marked_));
            checkAbout();
        }
        loaded(error, messages.size() < Paging::PAGE, why);
    });
}

// The newest messages are on the list, `few` when they are less than a page, or
// they did not come.
void Conversation::loaded(const QString &error, bool few, Load why)
{
    fetching_ = false;
    failed_ = !error.isEmpty();
    // One that is being opened begins with whatever comes next.
    behind_ = failed_ && why != Load::Open;
    if (failed_) {
        endHunt();
        // What is there may not be the newest any more. An empty list says so
        // itself.
        const QString told = explain(error, "Could not load the messages");
        if (!items_.isEmpty())
            Q_EMIT toast(told);
    }
    opening_ = false;
    const auto early = std::exchange(early_, {});
    for (const QJsonObject &event : early)
        apply(event, false);
    setLoading(false);
    seek(key());
    bringAgain();
    if (!error.isEmpty()) {
        // An empty list cannot be scrolled to ask again.
        if (items_.isEmpty())
            QTimer::singleShot(paging_.failed(false).ms, this, [this, generation = generation_] {
                if (generation == generation_)
                    loadOlder(false);
            });
    } else if (few && !paging_.fromStore()) {
        // Little or nothing stored yet: ask the network right away.
        loadOlder(false);
    } else {
        Q_EMIT paged(false);
    }
    lookFor();
    say();
}

// Asks for the messages of a conversation that goes by another id, page by page
// until the oldest one that is on the list, so that whatever is being read stays
// there. Many newer ones may have come in between, as the two were one all along:
// those that are left when it was enough come with their page, as any.
void Conversation::mergeNext(const Merging &before)
{
    QJsonObject request = requestOf("get_messages");
    int limit = std::max(int(items_.size()), Paging::PAGE);
    if (before.oldest) {
        // Those of its time again, as with any other page.
        const auto count = [this](auto is) { return int(std::count_if(items_.cbegin(), items_.cend(), is)); };
        const int left = count([&](const Item &item) { return item.place.time <= *before.oldest; });
        limit = std::max(left, Paging::PAGE + count([&](const Item &item) { return item.place.time == *before.oldest; }));
        request["before"] = *before.oldest + 1;
    } else {
        request["before"] = QJsonValue::Null;
    }
    request["limit"] = limit;
    link_->request(request, this, [this, before, generation = generation_](const QJsonObject &answer, const QString &error) {
        if (generation != generation_)
            return;
        Merging now = before;
        const QJsonArray messages = answer["messages"].toArray();
        if (!messages.isEmpty()) {
            merge(messages, now.there);
            now.oldest = messages.first()["ts"].toInteger();
            now.left -= int(messages.size());
            const bool missing = items_.last().place.time <= *now.oldest && !now.there.contains(items_.last().message["id"].toString());
            if (missing && answer["more"].toBool() && now.left > 0) {
                mergeNext(now);
                return;
            }
        }
        if (error.isEmpty() || now.oldest) {
            // What did not come is not there, or comes with its page.
            for (int row = int(items_.size()); row-- > 0;)
                if (const QString id = items_.at(row).message["id"].toString(); !now.there.contains(id))
                    take(id);
            paging_.storeAnswered(!error.isEmpty() || answer["more"].toBool());
            Q_EMIT followed();
        }
        loaded(error, items_.size() < Paging::PAGE, Load::Follow);
    });
}

// Messages of a conversation that goes by another id take the rows of those that
// are here. `there` has the ids of all that came so far.
void Conversation::merge(const QJsonArray &messages, QSet<QString> &there)
{
    for (const QJsonValue &message : messages)
        if (const int at = find(message["id"].toString()); at >= 0 && items_[at].place.time == message["ts"].toInteger())
            there.insert(message["id"].toString());
    QJsonArray others;
    QString previous;
    for (const QJsonValue &value : messages) {
        QJsonObject message = value.toObject();
        const QString id = message["id"].toString();
        if (!there.contains(id)) {
            const auto was = std::find_if(items_.cbegin(), items_.cend(),
                [&](const Item &item) { return !there.contains(item.message["id"].toString()) && isSame(item.message, message); });
            const QString old = was == items_.cend() ? QString() : was->message["id"].toString();
            // What has its id here is one that was called so in the other
            // conversation.
            if (old != id)
                take(id);
            if (!old.isEmpty()) {
                message["replaces"] = old;
                others.append(message);
            }
        }
        put(message, {true, previous});
        there.insert(id);
        previous = id;
    }
    if (!others.isEmpty())
        Q_EMIT renumbered({{"event", "messages"}, {"account", account()}, {"chat", chat()}, {"messages", others}});
}

// What is kept of a conversation names messages: the one that is replied to, and
// the one that is being changed. When it got another id they may have others as
// well, and what one was called can be the name of another message there. So each
// is looked for at its place.
void Conversation::seek(const ChatKey &key)
{
    QList<QJsonObject> kept;
    const auto note = [&](const QJsonObject &message) {
        if (!message.isEmpty() && message["chat"].toString() != key.second && !kept.contains(message))
            kept.append(message);
    };
    if (isOpen() && key == this->key()) {
        note(answeredBy(reply_));
        if (editing_)
            note(editing_->message);
    }
    const Draft draft = drafts_.value(key);
    note(answeredBy(draft.reply));
    note(draft.edit);
    const QList<Unsent> unsent = unsent_.value(key);
    for (const Unsent &one : unsent)
        note(answeredBy(one.reply));
    for (const QJsonObject &was : std::as_const(kept))
        lookUp(key, was);
}

// Asks the store whether a message is still there.
void Conversation::lookUp(const ChatKey &key, const QJsonObject &was)
{
    // Those of one time are never on two pages.
    const QJsonObject request{{"method", "get_messages"}, {"account", key.first}, {"chat", key.second}, {"before", was["ts"].toInteger() + 1}, {"limit", 1}};
    link_->request(request, this, [this, key, was](const QJsonObject &answer, const QString &error) {
        // It is looked for again when the conversation is loaded, and when it
        // gets one more id.
        if (!error.isEmpty() || calledNow(key) != key)
            return;
        QList<QJsonObject> messages;
        const QJsonArray page = answer["messages"].toArray();
        for (const QJsonValue &message : page)
            messages.append(message.toObject());
        found(key, was, sameIn(messages, was));
    });
}

// The messages are in. The one that is answered, or changed, was chosen before
// that, maybe days ago: it may be another by now, or gone.
void Conversation::checkAbout()
{
    for (const QJsonObject &was : {answeredBy(reply_), editing_ ? editing_->message : QJsonObject()}) {
        // One of a chat that has another id now is looked for at its place.
        if (was.isEmpty() || was["chat"].toString() != chat())
            continue;
        const int at = find(was["id"].toString());
        if (at < 0 && paging_.fromStore())
            lookUp(key(), was);
        else if (at < 0 || items_.at(at).message != was)
            found(key(), was, at < 0 ? QJsonObject() : QJsonObject(items_.at(at).message));
    }
}

// A message that something kept of a conversation is about is `now`, or it is
// not there. Then there is nothing to answer, and what was made of it is a text
// of its own.
void Conversation::found(const ChatKey &key, const QJsonObject &was, const QJsonObject &now)
{
    const bool gone = now.isEmpty() || kindOf(now) == QLatin1String("deleted");
    const auto refresh = [&](QVariantMap &reply) {
        if (answeredBy(reply) != was)
            return false;
        reply = gone ? QVariantMap() : replyOf(now);
        return true;
    };
    if (isOpen() && key == this->key()) {
        if (refresh(reply_))
            Q_EMIT replyChanged();
        if (editing_ && editing_->message == was) {
            if (messages::isText(now))
                editing_->message = now;
            else
                leaveEditOf(was["id"].toString());
        }
    }
    if (const auto unsent = unsent_.find(key); unsent != unsent_.end())
        for (Unsent &one : *unsent)
            refresh(one.reply);
    if (const auto draft = drafts_.find(key); draft != drafts_.end()) {
        refresh(draft->reply);
        if (draft->edit == was) {
            if (messages::isText(now))
                draft->edit = now;
            else
                freeEdit(key, *draft);
        }
    }
    note(key);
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
    const bool fromStore = paging_.fromStore(), newest = fromStore && items_.isEmpty();
    QJsonObject request = requestOf(fromStore ? "get_messages" : "load_older");
    if (fromStore) {
        const auto loaded = std::count_if(items_.cbegin(), items_.cend(), [this](const Item &item) { return item.place.time == paging_.oldest(); });
        const Paging::Page page = paging_.next(loaded);
        request["before"] = page.before ? QJsonValue(*page.before) : QJsonValue();
        request["limit"] = page.limit;
    }
    fetching_ = true;
    setLoading(true);
    say();
    link_->request(request, this, [this, fromStore, newest, generation = generation_](const QJsonObject &answer, const QString &error) {
        if (generation != generation_)
            return;
        fetching_ = false;
        failed_ = !error.isEmpty();
        if (failed_) {
            // The account may be connecting, or the phone asleep, so there may
            // be more all the same. The list says that it failed.
            const QString told = explain(error, "Could not load the messages");
            const Paging::Rest pause = paging_.failed(asked_);
            if (hunting()) {
                // What the user wanted to go to cannot be reached now.
                endHunt();
                Q_EMIT toast(told);
            }
            rest(pause.ms, false, pause.again);
            say();
            return;
        }
        if (fromStore) {
            paging_.storeAnswered(answer["more"].toBool());
            page(answer["messages"].toArray());
            if (newest)
                behind_ = false;
            markFurther();
        } else {
            paging_.networkAnswered(answer["more"].toBool());
            if (items_.isEmpty())
                ++fruitless_;
        }
        rest(hunting() ? HUNT_SETTLE_MS : SETTLE_MS, true, false);
        say();
    });
}

void Conversation::tryAgain()
{
    if (!isOpen() || fetching_)
        return;
    rest_.stop();
    // A try that fails at once is to be seen as well.
    waiting_ = true;
    late_.stop();
    if (items_.isEmpty()) {
        loadNewest(Load::Open);
    } else if (behind_) {
        loadNewest(Load::Again);
    } else {
        loading_ = false;
        loadOlder(true);
    }
}

QString Conversation::says() const
{
    switch (says_) {
    case places::Says::Loading:
        return QStringLiteral("loading");
    case places::Says::Failed:
        return QStringLiteral("failed");
    case places::Says::Empty:
        return QStringLiteral("empty");
    case places::Says::Nothing:
        break;
    }
    return {};
}

void Conversation::setNearStart(bool near)
{
    if (near == nearStart_)
        return;
    nearStart_ = near;
    say();
    Q_EMIT saysChanged();
}

void Conversation::say()
{
    const bool waits = isOpen() && (fetching_ || hunting());
    if (!waits)
        late_.stop();
    else if (!waiting_)
        late_.start(places::LATE_MS);
    waiting_ = waits;
    places::Facts facts{.empty = items_.isEmpty(), .failed = failed_ || behind_, .nearStart = nearStart_, .more = more()};
    if (waits)
        facts.waits = late_.isActive() ? 0 : places::LATE_MS;
    auto says = isOpen() ? places::says(facts) : places::Says::Nothing;
    // Nobody greets in a group that was left.
    if (says == places::Says::Empty && !writes())
        says = places::Says::Nothing;
    const bool begins = isOpen() && !facts.empty && !facts.more;
    if (says == says_ && begins == begins_)
        return;
    says_ = says;
    begins_ = begins;
    Q_EMIT saysChanged();
}

// Finds the first message that was not read yet, once it is loaded or there is
// none older. Returns whether there is one now.
bool Conversation::markNew()
{
    const int from = marked_.isEmpty() ? 0 : find(marked_) + 1;
    if (from == 0 && !marked_.isEmpty())
        return false;
    QList<bool> received;
    for (int row = from; row < items_.size() && unread_ > 0; ++row)
        received.append(places::isReceived(items_.at(row).message));
    if (const auto place = places::unreadPlace(received, unread_); place && (place->missing == 0 || !paging_.fromStore())) {
        setMark(items_.at(from + place->row).message["id"].toString());
        unread_ = place->missing;
    }
    return !marked_.isEmpty();
}

void Conversation::markFurther()
{
    const QString before = marked_;
    // Whoever looks for a message goes there.
    if (unread_ > 0 && markNew() && marked_ != before && !hunting())
        Q_EMIT newsMoved(shownAt(marked_));
}

void Conversation::setMark(const QString &id)
{
    const QString before = std::exchange(marked_, id);
    for (const QString &one : {before, id})
        if (const int row = one.isEmpty() ? -1 : shownAt(one); row >= 0) {
            Q_EMIT dataChanged(index(row), index(row), {NewsRole});
            // It parts the ones above it from those beneath, whoever sent them.
            placeAgain(row);
        }
}

// What is new counts as seen.
void Conversation::dropMark()
{
    unread_ = 0;
    setMark({});
}

void Conversation::outOfSight()
{
    writeDrafts();
    dropMark();
}

void Conversation::comeBack(int unread)
{
    if (!isOpen() || unread <= 0)
        return;
    dropMark();
    unread_ = unread;
    // The first page marks them when it comes.
    if (!opening_ && markNew())
        Q_EMIT newsFound(shownAt(marked_));
}

void Conversation::reach(const QString &message)
{
    hunt_ = Hunt(message);
    Q_EMIT huntingChanged();
    lookFor();
    say();
}

void Conversation::lookFor()
{
    if (!hunting())
        return;
    const int row = find(hunt_.id());
    if (row < 0 && loading_) {
        // Whoever is loading looks again when that is done. From here on the
        // user waits for it.
        if (!opening_)
            loadOlder(true);
        return;
    }
    switch (hunt_.step(row >= 0, more() ? paging_.source() : Paging::Source::None)) {
    case Hunt::Show: {
        endHunt();
        // A part of an album is in the row of the first one.
        const int shown = runOf(row).last;
        Q_EMIT reached(shown, items_.at(shown).message["id"].toString());
        break;
    }
    case Hunt::Ask:
        loadOlder(true);
        break;
    case Hunt::GiveUp:
        endHunt();
        Q_EMIT toast(text("That message is too far back to show here"));
        break;
    }
}

void Conversation::endHunt()
{
    if (!hunting())
        return;
    hunt_ = Hunt();
    Q_EMIT huntingChanged();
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
    if (!failed_ || !rest_.isActive())
        return;
    const int rested = rest_.interval() - rest_.remainingTime();
    rest(std::max(0, Paging::restMs - rested), false, true);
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
    if (at >= 0 && editing_)
        stopEdit();
    reply_ = at < 0 ? QVariantMap() : replyOf(items_[at].message);
    Q_EMIT replyChanged();
    if (at >= 0)
        Q_EMIT replying();
}

bool Conversation::isAnswered(const QString &message) const
{
    return !message.isEmpty() && reply_.value(QStringLiteral("id")).toString() == message;
}

void Conversation::edit(const QString &message)
{
    const int at = now(message);
    if (at < 0 || !messages::isText(items_[at].message))
        return;
    const QJsonObject edited = items_[at].message;
    startEdit(edited, bodyOf(edited));
}

void Conversation::editLast()
{
    // The newest one is the first.
    for (const Item &item : std::as_const(items_)) {
        const QJsonObject &message = item.message;
        if (message["outgoing"].toBool() && menu::entries(message, gatesOf(message)).contains(menu::Entry::Edit)) {
            edit(message["id"].toString());
            return;
        }
    }
}

void Conversation::startEdit(const QJsonObject &message, const QString &text)
{
    reply_.clear();
    // From one message to another, what comes back is still what was being
    // written before the first.
    const QString before = editing_ ? editing_->before : draft_;
    editing_ = Editing{message, before};
    draft_ = text;
    Q_EMIT replyChanged();
    Q_EMIT rewritten(text);
    Q_EMIT replying();
}

// Leaves the message as it is, and brings back what was being written before.
// Returns the message that was being changed.
QJsonObject Conversation::stopEdit()
{
    if (!editing_)
        return {};
    const Editing was = *std::exchange(editing_, {});
    draft_ = was.before;
    Q_EMIT replyChanged();
    Q_EMIT rewritten(was.before);
    return was.message;
}

void Conversation::leaveBar()
{
    if (editing_)
        stopEdit();
    else
        replyTo({});
}

// A message that is gone cannot be changed. What the user made of it stays in
// the entry.
void Conversation::leaveEditOf(const QString &message)
{
    if (!editing_ || editing_->message["id"].toString() != message)
        return;
    const QString written = draft_;
    if (!isSameText(stopEdit(), written) && !written.trimmed().isEmpty())
        giveBack(key(), {{++turn_, written, {}}});
}

void Conversation::sendEdit(const QString &body)
{
    const QJsonObject message = stopEdit();
    if (isSameText(message, body))
        return;
    QJsonObject request = requestOf("edit_message");
    request["message"] = message["id"];
    request["body"] = body;
    request["entities"] = QJsonValue();
    link_->request(request, this, [this, key = key(), message, body](const QJsonObject &, const QString &error) {
        if (error.isEmpty())
            return;
        Q_EMIT toast(explain(error, "Could not change the message"));
        // The new text exists nowhere else: the user can try once more, or has
        // it with what is written by now. The message may have been deleted
        // meanwhile.
        const int at = is(key) && !editing_ && reply_.isEmpty() ? now(message["id"].toString()) : -1;
        if (at >= 0 && messages::isText(items_[at].message))
            startEdit(QJsonObject(items_[at].message), body);
        else
            giveBack(key, {{++turn_, body, {}}});
    });
}

// In a conversation that was left, the message that was being answered can be
// deleted, and one that was being changed: what the user made of that is a text
// of its own then.
void Conversation::keepDrafts(const QJsonObject &event)
{
    const ChatKey key{event["account"].toString(), event["chat"].toString()};
    const auto draft = drafts_.find(key);
    if (draft == drafts_.end())
        return;
    const auto is = [&event](const QString &id, const auto &gone) {
        if (id.isEmpty())
            return false;
        if (event["event"].toString() == QLatin1String("message_removed"))
            return event["message"].toString() == id;
        const QJsonArray messages = event["messages"].toArray();
        return std::any_of(messages.begin(), messages.end(), [&](const QJsonValue &one) { return one["id"].toString() == id && gone(one.toObject()); });
    };
    if (is(draft->reply.value("id").toString(), [](const QJsonObject &message) { return kindOf(message) == QLatin1String("deleted"); }))
        draft->reply.clear();
    if (is(draft->edit.value("id").toString(), [](const QJsonObject &message) { return !messages::isText(message); }))
        freeEdit(key, *draft);
    note(key);
}

void Conversation::freeEdit(const ChatKey &key, Draft &draft)
{
    if (!draft.edit.isEmpty() && !isSameText(draft.edit, draft.edited) && !draft.edited.trimmed().isEmpty())
        giveBack(key, {{++turn_, draft.edited, {}}});
    draft.edit = {};
}

// None of the messages of a chat is left. What is being written there stays,
// without the one that it was about.
void Conversation::startOver(const ChatKey &key)
{
    if (isOpen() && key == this->key()) {
        if (editing_)
            leaveEditOf(editing_->message["id"].toString());
        if (!reply_.isEmpty())
            replyTo({});
        dropMark();
        // The network would only bring again what was cleared.
        fruitless_ = places::FRUITLESS;
        reload();
    } else if (const auto draft = drafts_.find(key); draft != drafts_.end()) {
        draft->reply.clear();
        freeEdit(key, *draft);
        note(key);
    }
}

void Conversation::setDraft(const QString &draft)
{
    if (std::exchange(draft_, draft) != draft)
        note(key());
}

void Conversation::keepDraftsIn(const QString &path)
{
    file_.emplace(path);
    const QList<Kept> all = file_->read();
    for (const Kept &kept : all) {
        drafts_[kept.chat] = {kept.text, replyOf(kept.reply), {}, kept.edit, kept.edited};
        if (!kept.recording.isEmpty()) {
            recordings_[kept.chat] = kept.recording;
            Q_EMIT recordingKept(kept.chat.first, kept.chat.second, kept.recording);
        }
        note(kept.chat);
    }
}

Kept Conversation::waitingIn(const ChatKey &key) const
{
    Draft draft = drafts_.value(key);
    if (isOpen() && key == this->key()) {
        if (editing_)
            draft = {editing_->before, {}, {}, editing_->message, draft_};
        else
            draft = {draft_, reply_, {}, {}, {}};
    }
    Kept out{key, draft.text, answeredBy(draft.reply), draft.edit, draft.edited, recordings_.value(key)};
    // Those that were not taken come before what was written since.
    if (const QList<Unsent> unsent = unsent_.value(key); !unsent.isEmpty()) {
        const QString before = textOf(unsent);
        out.text = out.text.trimmed().isEmpty() ? before : before + QLatin1Char('\n') + out.text;
        for (const Unsent &one : unsent)
            if (out.reply.isEmpty() && out.edit.isEmpty())
                out.reply = answeredBy(one.reply);
    }
    return out;
}

QList<ChatKey> Conversation::waiting() const
{
    QSet<ChatKey> all;
    for (const QList<ChatKey> &some : {drafts_.keys(), unsent_.keys(), recordings_.keys()})
        all.unite({some.begin(), some.end()});
    if (isOpen())
        all.insert(key());
    return all.values();
}

void Conversation::note(const ChatKey &key)
{
    if (key.second.isEmpty())
        return;
    chats_->setDraft(key, waitingIn(key).line());
    if (file_)
        quiet_.start(quietMs);
}

void Conversation::writeDrafts()
{
    quiet_.stop();
    if (!file_)
        return;
    QList<Kept> all;
    const QList<ChatKey> keys = waiting();
    for (const ChatKey &key : keys)
        all.append(waitingIn(key));
    file_->write(all);
}

void Conversation::holdRecording(const ChatKey &key, const QJsonObject &media)
{
    if (media == recordings_.value(key))
        return;
    if (media.isEmpty())
        recordings_.remove(key);
    else
        recordings_.insert(key, media);
    note(key);
}

void Conversation::forgetDraft(const ChatKey &key)
{
    drafts_.remove(key);
    unsent_.remove(key);
    if (recordings_.remove(key))
        Q_EMIT draftDropped(key);
    note(key);
}

// What waits in chats that are not there any more goes. An account without any
// chat may still be fetching them.
void Conversation::dropLost()
{
    // None does not mean that there is none, before the daemon said so.
    if (accounts_->empty() && !accounts_->loaded())
        return;
    QSet<QString> fetched;
    const QList<QJsonObject> chats = chats_->all();
    for (const QJsonObject &chat : chats)
        fetched.insert(chat["account"].toString());
    const QList<ChatKey> keys = waiting();
    for (const ChatKey &key : keys) {
        const bool open = isOpen() && key == this->key();
        const bool there = chats_->contains(key) || (!accounts_->find(key.first).isEmpty() && !fetched.contains(key.first));
        if (!open && !there)
            forgetDraft(key);
    }
}

void Conversation::deliver(const QJsonObject &request, const std::function<void(const QString &)> &done)
{
    if (request["account"].toString() == account() && request["chat"].toString() == chat()) {
        dropMark();
        Q_EMIT sent();
    }
    link_->request(request, this, [done](const QJsonObject &, const QString &error) {
        if (!error.isEmpty())
            qCWarning(LOG) << "[chat] sending:" << error;
        done(error);
    });
}

QVariantMap Conversation::takeReply(const ChatKey &of)
{
    if (!is(of) || reply_.isEmpty())
        return {};
    const QVariantMap reply = reply_;
    replyTo({});
    return reply;
}

void Conversation::replyAgain(const ChatKey &of, const QVariantMap &reply)
{
    if (!is(of) || reply.isEmpty() || !reply_.isEmpty() || editing_)
        return;
    reply_ = reply;
    Q_EMIT replyChanged();
    seek(key());
}

QVariantMap Conversation::replyNow(const ChatKey &of, const QVariantMap &reply) const
{
    const QJsonObject was = answeredBy(reply);
    if (was.isEmpty() || was["chat"].toString() == of.second)
        return reply;
    QList<QJsonObject> messages;
    if (is(of))
        for (const Item &item : items_)
            if (item.message["chat"].toString() == of.second)
                messages.append(item.message);
    const QJsonObject now = sameIn(messages, was);
    if (now.isEmpty() || kindOf(now) == QLatin1String("deleted"))
        return {};
    QVariantMap out = reply;
    out["id"] = now["id"].toString();
    out["message"] = now;
    return out;
}

QJsonValue Conversation::quotable(const QString &account, const QVariantMap &reply) const
{
    if (reply.isEmpty() || !link_->has(QStringLiteral("resend")) || !features(account)["reply_media"].toBool())
        return {};
    return reply["id"].toString();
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
    if (!isOpen() || !writes() || trimmed.isEmpty())
        return;
    if (editing_) {
        sendEdit(trimmed);
        writing(false);
        return;
    }
    QJsonObject request = requestOf("send_text");
    request["body"] = trimmed;
    request["reply_to"] = reply_.isEmpty() ? QJsonValue() : QJsonValue(reply_["id"].toString());
    const Unsent unsent{++turn_, trimmed, reply_};
    // What was given back before is part of this one, if it was still there.
    returned_.clear();
    replyTo({});
    writing(false);
    deliver(request, [this, key = key(), unsent](const QString &error) {
        if (error.isEmpty())
            return;
        Q_EMIT toast(explain(error, "Could not send the message"));
        giveBack(key, {unsent});
    });
}

// The daemon did not take these messages, so they exist nowhere else: they go
// back to where they were written.
void Conversation::giveBack(const ChatKey &key, const QList<Unsent> &unsent)
{
    if (!is(key)) {
        // That conversation was left meanwhile: they wait until it is opened.
        const ChatKey now = calledNow(key);
        QList<Unsent> &waiting = unsent_[now];
        waiting.append(unsent);
        sort(waiting);
        note(now);
        seek(now);
        return;
    }
    // Of several, the reply of the first.
    for (const Unsent &one : unsent) {
        if (!editing_ && reply_.isEmpty() && !one.reply.isEmpty()) {
            reply_ = one.reply;
            Q_EMIT replyChanged();
        }
    }
    returning_.append(unsent);
    if (editing_)
        // The entry has the text of a message.
        editing_->before = restored(editing_->before);
    else
        Q_EMIT returned();
    seek(this->key());
}

void Conversation::sendRecording(const QString &account, const QString &chat, const QJsonObject &media)
{
    // It may have been begun under another id.
    const ChatKey to = calledNow({account, chat});
    const QVariantMap reply = takeReply(to);
    QJsonObject sent = media;
    sent["reply_to"] = quotable(account, reply);
    deliver({{"method", "send_media"}, {"account", to.first}, {"chat", to.second}, {"media", sent}}, [=, this](const QString &error) {
        if (error.isEmpty())
            return;
        Q_EMIT toast(text("Could not send the file"));
        replyAgain(to, reply);
        const ChatKey now = calledNow(to);
        Q_EMIT recordingRefused(now.first, now.second, media);
    });
}

void Conversation::sendSticker(const QString &sticker)
{
    if (!isOpen() || !writes())
        return;
    const QVariantMap reply = takeReply(key());
    QJsonObject request = requestOf("send_sticker");
    request["sticker"] = sticker;
    if (const QJsonValue answered = quotable(account(), reply); !answered.isNull())
        request["reply_to"] = answered;
    deliver(request, [this, key = key(), reply](const QString &error) {
        if (error.isEmpty())
            return;
        Q_EMIT toast(text("Could not send the sticker"));
        replyAgain(key, reply);
    });
}

void Conversation::recording(bool active)
{
    if (active == notice_.isActive())
        return;
    if (!active) {
        notice_.stop();
        link_->send({{"method", "typing"}, {"account", recordingIn_.first}, {"chat", recordingIn_.second}, {"active", false}, {"voice", true}});
        return;
    }
    if (!isOpen() || !link_->has(QStringLiteral("recording")) || !features(account())["recording"].toBool())
        return;
    recordingIn_ = key();
    link_->send({{"method", "typing"}, {"account", account()}, {"chat", chat()}, {"active", true}, {"voice", true}});
    notice_.start();
}

void Conversation::call(bool video)
{
    if (!isOpen())
        return;
    const QJsonObject action{{"action", "start"}, {"chat", chat()}, {"video", video}};
    act({{"method", "call"}, {"account", account()}, {"action", action}}, QT_TR_NOOP("Could not start the call"));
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
        stopFile(items_[at]);
    } else if (state.view == media::View::Here) {
        present(items_[at], false);
    } else {
        const QString kind = kindOf(items_[at].message);
        if (kind == QLatin1String("video") || kind == QLatin1String("file"))
            expected_ = message;
        ask(message, true);
    }
}

void Conversation::touch(const Item &item)
{
    if (stateOf(item).coming())
        stopFile(item);
    else if (!item.here)
        ask(item.message["id"].toString(), true);
}

void Conversation::stopFile(const Item &item)
{
    if (!stateOf(item).stoppable)
        return;
    const QString id = item.message["id"].toString();
    transfers_->cancel(account(), chat(), id);
    const auto fetches = fetches_;
    for (const std::shared_ptr<Fetch> &fetch : fetches) {
        if (!is(fetch->of) || nameNow(fetch->message) != id)
            continue;
        fetch->stopped = true;
        if (fetch->ended)
            finish(fetch, QStringLiteral("Cancelled"));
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
            Q_EMIT toast(explain(error, "Could not download"));
    });
}

void Conversation::bring(const ChatKey &from, const QString &message, const std::function<void(const QString &)> &done)
{
    const auto fetch = std::make_shared<Fetch>(Fetch{calledNow(from), message, done});
    fetches_.append(fetch);
    if (key() == fetch->of) {
        asking_.insert(message);
        refused_.remove(message);
        toldOf(message);
    }
    const QJsonObject request{{"method", "fetch_media"}, {"account", fetch->of.first}, {"chat", fetch->of.second}, {"message", message}};
    // On success the message comes back with its file.
    link_->request(request, this, [this, fetch](const QJsonObject &, const QString &error) {
        // When it was not the user, it may be that the conversation gets
        // another id: the daemon ends what is on its way there, and says so
        // before it tells of that, or after.
        fetch->ended = error == QLatin1String("Cancelled") && !fetch->stopped && link_->has(QStringLiteral("identity"));
        if (!fetch->ended) {
            finish(fetch, error);
            return;
        }
        bringAgain();
        QTimer::singleShot(renameMs, this, [this, fetch] {
            if (calledNow(fetch->of) == fetch->of)
                finish(fetch, QStringLiteral("Cancelled"));
        });
    });
}

// Asks once more for the files that the daemon let go of as their conversation
// got another id. Its messages may have others, too: those of the one on screen
// are known once they are in.
void Conversation::bringAgain()
{
    const auto fetches = fetches_;
    for (const std::shared_ptr<Fetch> &fetch : fetches) {
        const ChatKey now = calledNow(fetch->of);
        const bool here = now == key();
        if (!fetch->ended || now == fetch->of || (here && opening_) || !fetches_.removeOne(fetch))
            continue;
        if (here)
            asking_.remove(fetch->message);
        bring(now, here ? nameNow(fetch->message) : fetch->message, fetch->done);
    }
}

void Conversation::finish(const std::shared_ptr<Fetch> &fetch, const QString &error)
{
    if (!fetches_.removeOne(fetch))
        return;
    if (is(fetch->of)) {
        const QString message = nameNow(fetch->message);
        asking_.remove(message);
        if (!error.isEmpty() && error != QLatin1String("Cancelled"))
            refused_.insert(message);
        if (!error.isEmpty() && expected_ == message)
            expected_.clear();
        toldOf(message);
    }
    fetch->done(error);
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
    const ChatKey now = calledNow(of);
    if (transfers_->known())
        link_->send({{"method", "fetch_media"}, {"account", now.first}, {"chat", now.second}, {"message", message}});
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

QVariantMap Conversation::about(const QJsonObject &message) const
{
    const QString who = senderOf(message);
    return {{"who", who.isEmpty() ? name() : who}, {"when", messages::stamp(message["ts"].toInteger())}, {"text", bodyOf(message)}};
}

void Conversation::act(const QJsonObject &request, const QString &action)
{
    link_->request(request, this, [this, request, action](const QJsonObject &, const QString &error) {
        if (!error.isEmpty())
            Q_EMIT failed(explain(error, action), mayPass(error) ? Again([this, request, action] { act(request, action); }) : Again());
    });
}

void Conversation::react(const QString &message, const QString &emoji)
{
    const int at = now(message);
    bool given = false;
    const QJsonArray reactions = at < 0 ? QJsonArray() : items_[at].message["reactions"].toArray();
    for (const QJsonValue &one : reactions)
        given |= one["mine"].toBool() && one["emoji"].toString() == emoji;
    QJsonObject request = requestOf("react");
    request["message"] = nameNow(message);
    request["emoji"] = given ? QString() : emoji;
    act(request, QT_TR_NOOP("Could not react"));
}

void Conversation::resend(const QString &message, bool asFile)
{
    QJsonObject request = requestOf("resend");
    request["message"] = nameNow(message);
    request["as_file"] = asFile;
    act(request, QT_TR_NOOP("Could not send the message"));
}

void Conversation::remove(const QString &message, bool forEveryone)
{
    QJsonObject request = requestOf("delete_message");
    request["message"] = nameNow(message);
    request["for_everyone"] = forEveryone;
    act(request, QT_TR_NOOP("Could not delete the message"));
}

void Conversation::dropFile(const QString &message)
{
    QJsonObject request = requestOf("drop_media");
    request["message"] = message;
    link_->request(request, this, [this, message](const QJsonObject &, const QString &error) {
        if (!error.isEmpty()) {
            Q_EMIT toast(explain(error, "Could not delete the file"));
            return;
        }
        // It is reported without a name, and may not have been yet.
        lookAgain();
        Q_EMIT fileDropped(message);
    });
}

void Conversation::saveCopy(const QString &from, const QUrl &to)
{
    const QString target = to.toLocalFile();
    if (target.isEmpty())
        return;
    QThreadPool::globalInstance()->start([that = QPointer(this), from, target] {
        if (onefile::copy(from, target))
            return;
        QMetaObject::invokeMethod(qApp, [that] {
            if (that)
                Q_EMIT that->toast(text("Could not save the file"));
        });
    });
}

void Conversation::forward(const QString &account, const QString &chat, const QString &message, const QString &toAccount, const QString &toChat)
{
    const ChatKey from = calledNow({account, chat}), to = calledNow({toAccount, toChat});
    const QJsonObject request{{"method", "forward"}, {"account", from.first}, {"chat", from.second}, {"message", message}, {"to_account", to.first}, {"to_chat", to.second}};
    link_->request(request, this, [this](const QJsonObject &, const QString &error) {
        Q_EMIT toast(error.isEmpty() ? text("Sent") : explain(error, "Could not forward the message"));
    });
}

void Conversation::setKeepMedia(bool keep)
{
    QJsonObject request = requestOf("set_chat_keep_media");
    request["keep"] = keep;
    act(request, QT_TR_NOOP("Could not change the chat"));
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
    const int at = now(message);
    return at < 0 ? QVariantMap() : menuOf(items_[at].message);
}

menu::Gates Conversation::gatesOf(const QJsonObject &message) const
{
    return {link_->has(QStringLiteral("resend")), link_->has(QStringLiteral("edit")), link_->has(QStringLiteral("forward")),
        link_->has(QStringLiteral("storage")), features(account())["edit"].toBool(), messages::isMedia(message) && hasFile(message), onefile::isOurs(message["content"]["path"].toString()),
        !networks::forStickers(accounts_->raw()).isEmpty(), answers()};
}

QVariantMap Conversation::menuOf(const QJsonObject &message) const
{
    const QString path = message["content"]["path"].toString();
    const QStringList linked = networks::forStickers(accounts_->raw());
    QVariantList entries, details, keep;
    const QList<menu::Entry> offered = menu::entries(message, gatesOf(message));
    for (const menu::Entry entry : offered) {
        entries.append(QVariantMap{{"name", menu::name(entry)}, {"text", menu::label(entry)}, {"icon", menu::icon(entry)}});
        if (entry == menu::Entry::Keep)
            for (const QString &network : linked)
                keep.append(QVariantMap{{"network", network}, {"title", textWith("Save in {}", networks::nameFor(network, accounts_->raw()))},
                    {"icon", networks::icon(network)}});
    }
    const QList<menu::Line> lines = offered.isEmpty() ? QList<menu::Line>() : menu::details(message);
    for (const menu::Line &line : lines)
        details.append(QVariantMap{{"name", line.name}, {"value", line.value}});
    QString mine;
    const QJsonArray reactions = message["reactions"].toArray();
    for (const QJsonValue &one : reactions)
        if (one["mine"].toBool())
            mine = one["emoji"].toString();
    return {{"account", account()}, {"chat", chat()}, {"message", message["id"].toString()}, {"entries", entries},
        {"reacts", !textOnly() && menu::canReact(message)}, {"mine", mine}, {"text", messages::textOf(message)}, {"path", path}, {"copyName", onefile::copyName(message)},
        {"line", messages::oneLine(summary(message))},
        {"everyone", message["outgoing"].toBool() && message["status"].toString() != QLatin1String("failed") && features(account())["delete"].toBool()},
        {"atOnce", menu::deletesAtOnce(message)}, {"details", details}, {"keep", keep}};
}
