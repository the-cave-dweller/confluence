// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#pragma once
#include "Conversation.h"

#include <array>

// The media of some kinds of the conversation on screen, or the messages of it
// that have a link, the newest first, as far back as was asked for. The daemon
// gives them a page at a time, whether their messages are loaded or not, and
// what it reports afterwards goes to its place.
class MediaList : public QAbstractListModel
{
    Q_OBJECT
    // There are none, and none are to come.
    Q_PROPERTY(bool empty READ empty NOTIFY stateChanged)
    Q_PROPERTY(bool loading READ loading NOTIFY stateChanged)
public:
    enum Role {
        // {who, when, text}: what is said of it.
        AboutRole = Qt::UserRole + 1000,
        // The links in it, and all that it says when that is more than links.
        LinksRole, BesidesRole,
    };

    MediaList(Link *link, Conversation *chat, const QStringList &kinds, QObject *parent = nullptr);
    // Without kinds, those with a link.
    MediaList(Link *link, Conversation *chat, QObject *parent = nullptr) : MediaList(link, chat, QStringList(), parent) {}
    // Whether a message is one of those of a list.
    static bool belongs(const QStringList &kinds, const QJsonObject &message);
    // The links in what somebody wrote, also under a picture, each once.
    static QStringList linksOf(const QJsonObject &message);

    // Starts anew with the conversation on screen: from its newest message, or
    // from what is before one of them.
    void start(const std::optional<Conversation::Item> &before = {});
    void stop();
    // Asks for the next page, if there may be one and none is on its way.
    Q_INVOKABLE void more();
    // The user touched one: it opens, or it is asked for and opens when it
    // comes, or it is no longer asked for.
    Q_INVOKABLE void touch(const QString &message);

    bool empty() const { return items_.isEmpty() && (back_.ended() || !running_); }
    bool loading() const { return back_.asking(); }
    const QList<Conversation::Item> &items() const { return items_; }
    // A message and those after it, in their order.
    QList<QJsonObject> since(const QString &message) const;

    int rowCount(const QModelIndex &parent = {}) const override { return parent.isValid() ? 0 : int(items_.size()); }
    QVariant data(const QModelIndex &index, int role) const override;
    QHash<int, QByteArray> roleNames() const override;

    // What to do with a list for a message the daemon reported.
    struct Change {
        enum What { Replace, Insert, Remove, Nothing };
        What what = Nothing;
        int at = -1;
        bool operator==(const Change &) const = default;
    };
    // `ended`: the list goes back to the beginning of the conversation.
    static Change change(const QList<Conversation::Item> &list, const QJsonObject &message, bool belongs, bool ended);

Q_SIGNALS:
    void stateChanged();
    // A page came; there may be room on screen for more.
    void paged();
    void toast(const QString &text);

private:
    int find(const QString &id) const;
    void hear(const QJsonObject &event);
    void take(const QJsonObject &message);
    void drop(int at);
    void lookAgain();

    Link *link_;
    Conversation *chat_;
    const QStringList kinds_;
    QList<Conversation::Item> items_;
    Back back_;
    // The one that opens when it comes.
    QString expected_;
    // Goes up with every start, so that late answers are dropped.
    int turn_ = 0;
    bool running_ = false;
};

// `Shared` in QML: everything that was sent in the conversation on screen, a
// list for each tab of its page.
class Shared : public QObject
{
    Q_OBJECT
    Q_PROPERTY(MediaList *looks READ looks CONSTANT)
    Q_PROPERTY(MediaList *files READ files CONSTANT)
    Q_PROPERTY(MediaList *sounds READ sounds CONSTANT)
    Q_PROPERTY(MediaList *links READ links CONSTANT)
public:
    Shared(Link *link, Conversation *chat, QObject *parent = nullptr);

    MediaList *looks() { return &looks_; }
    MediaList *files() { return &files_; }
    MediaList *sounds() { return &sounds_; }
    MediaList *links() { return &links_; }
    // They are held while their page is open.
    Q_INVOKABLE void open();
    Q_INVOKABLE void close();

Q_SIGNALS:
    void toast(const QString &text);

private:
    std::array<MediaList *, 4> all() { return {&looks_, &files_, &sounds_, &links_}; }

    MediaList looks_, files_, sounds_, links_;
};
