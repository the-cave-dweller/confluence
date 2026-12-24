// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#include "Gallery.h"

#include "Conversation.h"

#include <QSet>

namespace {

constexpr int ABOUT = Qt::UserRole + 1000;

const QList<int> ROLES{Conversation::IdRole, Conversation::KindRole, Conversation::PathRole, Conversation::ThumbnailRole, Conversation::ViewRole,
    Conversation::PercentRole, Conversation::NoteRole, Conversation::AnimatedRole, Conversation::WidthRole, Conversation::HeightRole, ABOUT};

} // namespace

Gallery::Gallery(Conversation *chat, QObject *parent)
    : QAbstractListModel(parent)
    , chat_(chat)
{
    connect(chat, &Conversation::rowsInserted, this, &Gallery::sync);
    connect(chat, &Conversation::rowsRemoved, this, &Gallery::sync);
    connect(chat, &Conversation::dataChanged, this, [this](const QModelIndex &from, const QModelIndex &to, const QList<int> &roles) {
        refresh(from.row(), to.row(), roles);
    });
    // When another conversation follows, whoever opened this closes it.
    connect(chat, &Conversation::modelReset, this, [this] { waiting_ = true; });
    connect(chat, &Conversation::reloaded, this, [this] {
        waiting_ = false;
        sync();
        refresh(0, chat_->rowCount() - 1, {});
    });
}

int Gallery::open(const QString &message)
{
    beginResetModel();
    pages_.clear();
    shown_ = message;
    before_.clear();
    waiting_ = false;
    endResetModel();
    sync();
    const int at = rowOf(message);
    if (at < 0)
        close();
    else
        Q_EMIT shownChanged();
    return at;
}

void Gallery::close()
{
    beginResetModel();
    pages_.clear();
    shown_.clear();
    before_.clear();
    endResetModel();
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

void Gallery::setShown(const QString &message)
{
    if (message == shown_)
        return;
    before_ = std::exchange(shown_, message);
    Q_EMIT shownChanged();
    // Not while the view that says so is at work.
    QMetaObject::invokeMethod(this, &Gallery::sync, Qt::QueuedConnection);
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
    const QHash<int, QByteArray> all = chat_->roleNames();
    QHash<int, QByteArray> out;
    for (const int role : ROLES)
        out[role] = role == ABOUT ? QByteArrayLiteral("about") : all[role];
    return out;
}

QVariant Gallery::now(int row, int role) const
{
    const QModelIndex at = chat_->index(row);
    return role == ABOUT ? QVariant(chat_->about(at.data(Conversation::IdRole).toString())) : at.data(role);
}

bool Gallery::isPage(int row) const
{
    const QString kind = now(row, Conversation::KindRole).toString();
    // The one on show may turn out to be no picture this program can draw.
    return kind == QLatin1String("video")
        || (kind == QLatin1String("image") && (now(row, Conversation::DrawableRole).toBool() || now(row, Conversation::IdRole).toString() == shown_));
}

void Gallery::sync()
{
    if (shown_.isEmpty() || waiting_)
        return;
    QList<int> rows;
    QSet<QString> there;
    for (int row = 0; row < chat_->rowCount(); ++row) {
        if (isPage(row)) {
            rows.append(row);
            there.insert(now(row, Conversation::IdRole).toString());
        }
    }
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
    for (const int row : std::as_const(rows)) {
        const int at = rowOf(now(row, Conversation::IdRole).toString());
        if (at >= 0) {
            next = std::max(next, at + 1);
            continue;
        }
        Page page;
        for (const int role : ROLES)
            page[role] = now(row, role);
        beginInsertRows({}, next, next);
        pages_.insert(next++, page);
        endInsertRows();
    }
}

void Gallery::refresh(int first, int last, const QList<int> &roles)
{
    if (shown_.isEmpty() || waiting_)
        return;
    bool others = false;
    for (int row = first; row <= last; ++row) {
        const int at = rowOf(now(row, Conversation::IdRole).toString());
        const bool page = isPage(row);
        others |= page != (at >= 0);
        if (!page || at < 0)
            continue;
        QList<int> changed;
        for (const int role : ROLES) {
            if (!roles.isEmpty() && !roles.contains(role))
                continue;
            const QVariant value = now(row, role);
            if (value != pages_[at][role]) {
                pages_[at][role] = value;
                changed.append(role);
            }
        }
        if (!changed.isEmpty())
            Q_EMIT dataChanged(index(at), index(at), changed);
    }
    if (others)
        sync();
}
