// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#include "Gallery.h"

#include "Messages.h"

#include <QSet>
#include <algorithm>

namespace {

// With so many pages left, or fewer, older ones are asked for.
constexpr int PAGES_LEFT = 3;

const QList<int> ROLES{Conversation::IdRole, Conversation::KindRole, Conversation::PathRole, Conversation::ThumbnailRole, Conversation::ViewRole,
    Conversation::PercentRole, Conversation::NoteRole, Conversation::AnimatedRole, Conversation::WidthRole, Conversation::HeightRole,
    Conversation::QualityRole,
    // After the state of the file: one that was sent is never away in between.
    Conversation::UploadRole, MediaList::AboutRole};

} // namespace

Gallery::Gallery(Link *link, Conversation *chat, QObject *parent)
    : QAbstractListModel(parent)
    , chat_(chat)
    , older_(link, chat, {QStringLiteral("image"), QStringLiteral("video")})
{
    follow(chat, chat->items());
    follow(&older_, older_.items());
    connect(&older_, &MediaList::paged, this, &Gallery::lookBack);
    // When another conversation follows, whoever opened this closes it.
    connect(chat, &Conversation::modelReset, this, [this] { waiting_ = true; });
    const auto again = [this] {
        waiting_ = false;
        // What lies between the messages that are loaded now and those before
        // them may be missing.
        older_.stop();
        began_ = false;
        refreshAll();
    };
    connect(chat, &Conversation::reloaded, this, again);
    connect(chat, &Conversation::followed, this, again);
}

void Gallery::follow(const QAbstractListModel *model, const QList<Item> &items)
{
    connect(model, &QAbstractListModel::rowsInserted, this, &Gallery::sync);
    connect(model, &QAbstractListModel::rowsRemoved, this, &Gallery::sync);
    connect(model, &QAbstractListModel::rowsMoved, this, &Gallery::sync);
    connect(model, &QAbstractListModel::dataChanged, this, [this, &items](const QModelIndex &from, const QModelIndex &to, const QList<int> &roles) {
        if (shown_.isEmpty() || waiting_)
            return;
        bool others = false;
        for (int row = from.row(); row <= to.row() && row < items.size(); ++row)
            others |= refresh(items[row], roles);
        if (others)
            sync();
    });
}

int Gallery::open(const QString &message, MediaList *of)
{
    if (of_ != of) {
        if (of_)
            of_->disconnect(this);
        of_ = of;
        if (of_) {
            follow(of_, of_->items());
            connect(of_, &MediaList::paged, this, &Gallery::lookBack);
        }
    }
    beginResetModel();
    pages_.clear();
    shown_ = message;
    before_.clear();
    waiting_ = false;
    endResetModel();
    older_.stop();
    began_ = false;
    sync();
    const int at = rowOf(message);
    if (at < 0) {
        close();
    } else {
        Q_EMIT shownChanged();
        lookBack();
    }
    return at;
}

void Gallery::close()
{
    beginResetModel();
    pages_.clear();
    shown_.clear();
    before_.clear();
    endResetModel();
    older_.stop();
    began_ = false;
    Q_EMIT shownChanged();
}

int Gallery::rowOf(const QString &message) const
{
    for (int row = 0; row < pages_.size(); ++row)
        if (messageAt(row) == message)
            return row;
    return -1;
}

QString Gallery::messageAt(int row) const
{
    return row >= 0 && row < pages_.size() ? pages_[row][Conversation::IdRole].toString() : QString();
}

const Gallery::Item *Gallery::find(const QString &message) const
{
    if (message.isEmpty())
        return nullptr;
    const QList<const Item *> all = sources();
    // One that was sent since then has another name.
    for (const char *name : {"id", "replaces"}) {
        const auto at = std::find_if(all.begin(), all.end(), [&](const Item *item) { return item->message[QLatin1String(name)].toString() == message; });
        if (at != all.end())
            return *at;
    }
    return nullptr;
}

QVariantMap Gallery::menuOf(const QString &message) const
{
    const Item *item = find(message);
    return item ? chat_->menuOf(item->message) : QVariantMap();
}

void Gallery::touch(const QString &message)
{
    if (const Item *item = find(message))
        chat_->touch(*item);
}

void Gallery::setShown(const QString &message)
{
    if (message == shown_)
        return;
    before_ = std::exchange(shown_, message);
    Q_EMIT shownChanged();
    // Not while the view that says so is at work.
    QMetaObject::invokeMethod(this, [this] {
        sync();
        lookBack();
    }, Qt::QueuedConnection);
}

int Gallery::rowCount(const QModelIndex &parent) const
{
    return parent.isValid() ? 0 : int(pages_.size());
}

QVariant Gallery::data(const QModelIndex &index, int role) const
{
    return checkIndex(index, CheckIndexOption::IndexIsValid) ? pages_[index.row()][role] : QVariant();
}

QHash<int, QByteArray> Gallery::roleNames() const
{
    const QHash<int, QByteArray> all = older_.roleNames();
    QHash<int, QByteArray> out;
    for (const int role : ROLES)
        out[role] = all[role];
    return out;
}

QList<const Gallery::Item *> Gallery::sources() const
{
    QList<const Item *> out;
    if (of_) {
        for (const Item &item : of_->items())
            out.append(&item);
        return out;
    }
    QSet<QString> loaded;
    for (const Item &item : chat_->items()) {
        out.append(&item);
        loaded.insert(item.message["id"].toString());
    }
    for (const Item &item : older_.items())
        if (!loaded.contains(item.message["id"].toString()))
            out.append(&item);
    return out;
}

QVariant Gallery::now(const Item &item, int role) const
{
    return role == MediaList::AboutRole ? QVariant(chat_->about(item.message)) : chat_->look(item, role);
}

bool Gallery::isPage(const Item &item) const
{
    const QString kind = messages::kindOf(item.message);
    // The one on show may turn out to be no picture this program can draw.
    return kind == QLatin1String("video")
        || (kind == QLatin1String("image") && (item.drawable || item.message["id"].toString() == shown_));
}

void Gallery::sync()
{
    if (shown_.isEmpty() || waiting_)
        return;
    QList<const Item *> all = sources();
    all.removeIf([this](const Item *item) { return !isPage(*item); });
    QSet<QString> there;
    for (const Item *item : std::as_const(all))
        there.insert(item->message["id"].toString());
    for (int at = int(pages_.size()) - 1; at >= 0; --at) {
        const QString id = messageAt(at);
        const bool stays = (id == shown_ || id == before_) && pages_[at][Conversation::ViewRole] == QLatin1String("here");
        if (there.contains(id) || stays)
            continue;
        beginRemoveRows({}, at, at);
        pages_.removeAt(at);
        endRemoveRows();
    }
    int next = 0;
    for (const Item *item : std::as_const(all)) {
        const int at = rowOf(item->message["id"].toString());
        if (at >= 0) {
            next = std::max(next, at + 1);
            continue;
        }
        Page page;
        for (const int role : ROLES)
            page[role] = now(*item, role);
        beginInsertRows({}, next, next);
        pages_.insert(next++, page);
        endInsertRows();
    }
}

bool Gallery::refresh(const Item &item, const QList<int> &roles)
{
    const QString id = item.message["id"].toString();
    int at = rowOf(id);
    if (const QString replaced = item.message["replaces"].toString(); at < 0 && !replaced.isEmpty()) {
        // It was sent, and has another name now.
        at = rowOf(replaced);
        if (at >= 0) {
            pages_[at][Conversation::IdRole] = id;
            if (before_ == replaced)
                before_ = id;
            Q_EMIT dataChanged(index(at), index(at), {Conversation::IdRole});
            if (shown_ == replaced) {
                shown_ = id;
                Q_EMIT shownChanged();
            }
        }
    }
    const bool page = isPage(item);
    if (!page || at < 0)
        return page != (at >= 0);
    QList<int> changed;
    for (const int role : ROLES) {
        if (!roles.isEmpty() && !roles.contains(role))
            continue;
        const QVariant value = now(item, role);
        if (value != pages_[at][role]) {
            pages_[at][role] = value;
            changed.append(role);
        }
    }
    if (!changed.isEmpty())
        Q_EMIT dataChanged(index(at), index(at), changed);
    return false;
}

void Gallery::refreshAll()
{
    if (shown_.isEmpty())
        return;
    sync();
    const QList<const Item *> all = sources();
    for (const Item *item : all)
        refresh(*item, {});
    lookBack();
}

// Asks for pictures and videos from before the ones that are here, when the
// user is about to run out of them.
void Gallery::lookBack()
{
    if (shown_.isEmpty() || waiting_ || rowOf(shown_) < pages_.size() - PAGES_LEFT)
        return;
    if (of_) {
        of_->more();
        return;
    }
    if (!std::exchange(began_, true) && !chat_->items().isEmpty())
        older_.start(chat_->items().last());
    older_.more();
}
