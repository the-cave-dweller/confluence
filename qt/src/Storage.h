// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#pragma once
#include "ChatList.h"
#include "Paging.h"

#include <QHash>
#include <QJsonObject>
#include <QObject>
#include <QVariantList>
#include <optional>

class Accounts;
class Link;

// What the daemon says of the files it keeps, in `usage` of its reply.
namespace usage {

// The kinds of files that can be cleared and have some, and after them the
// others that have some.
QList<QJsonObject> clearable(const QJsonObject &usage);
QList<QJsonObject> rows(const QJsonObject &usage);
// Everything the program takes, in one size.
QString taken(const QJsonObject &usage);
QString className(const QString &kind);
// Always the same one for a kind.
QString classColor(const QString &kind);
// How wide each part of a bar is, for its share. One that is hardly anything
// is still seen.
QList<qreal> widths(const QList<qint64> &sizes, qreal width);
// What is told after something was cleared.
QString freedText(qint64 freed);

} // namespace usage

// `Storage` in QML: what the files on this device take, by kind and by
// conversation, and clearing them. What comes of it is told as a toast.
class Storage : public QObject
{
    Q_OBJECT
    // Whether someone looks: it is asked for then, and again whenever a file
    // leaves.
    Q_PROPERTY(bool watched MEMBER watched_ WRITE setWatched NOTIFY watchedChanged)
    Q_PROPERTY(bool known READ known NOTIFY changed)
    // [{id, title, color, files, size, clearable}], those that can be cleared
    // first.
    Q_PROPERTY(QVariantList items READ items NOTIFY changed)
    // How much room is left on the device; empty when that is not known.
    Q_PROPERTY(QString free READ free NOTIFY changed)
    // The conversations with files, the one with the most first, and each by
    // its name there: {account, chat, name, avatar, files, size, keep, busy,
    // removable}.
    Q_PROPERTY(QStringList conversations MEMBER conversations_ NOTIFY conversationsChanged)
    Q_PROPERTY(QVariantMap about READ about NOTIFY changed)

public:
    Storage(Link *link, Accounts *accounts, ChatList *chats, QObject *parent = nullptr);

    const std::optional<QJsonObject> &usage() const { return usage_; }
    bool known() const { return usage_.has_value(); }
    void setWatched(bool watched);
    QVariantList items() const;
    QString free() const;
    QVariantMap about() const;

    // The width of each part of the bar, for the items that can be cleared.
    Q_INVOKABLE QList<qreal> widths(qreal width) const;
    Q_INVOKABLE void ask();
    // `days`: only files older than that; zero for all of them.
    Q_INVOKABLE void clear(const QStringList &kinds, int days);
    // Whether the files of a conversation stay when others leave by their age.
    Q_INVOKABLE void keep(const QString &account, const QString &chat, bool on);
    // Deletes the files of a conversation, message by message.
    Q_INVOKABLE void empty(const QString &account, const QString &chat);

Q_SIGNALS:
    void changed();
    void watchedChanged();
    void conversationsChanged();
    void toast(const QString &text);

private:
    // A conversation whose files are being deleted.
    struct Emptying {
        Back back;
        QStringList messages;
        // What was said of a file that could not be.
        QString refused;
        qint64 before = 0;
    };
    void take(const QJsonObject &usage);
    qint64 takenBy(const ChatKey &key) const;
    void readOn(const ChatKey &key);
    void dropNext(const ChatKey &key);
    void emptied(const ChatKey &key);

    Link *link_;
    Accounts *accounts_;
    ChatList *chats_;
    std::optional<QJsonObject> usage_;
    QStringList conversations_;
    QHash<ChatKey, Emptying> emptying_;
    bool watched_ = false, asking_ = false, stale_ = false;
};
