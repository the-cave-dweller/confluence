// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#pragma once
#include "MediaList.h"

#include <QHash>

// `Gallery` in QML: the pages of the viewer, the newest first. They are the
// pictures and videos among the loaded messages of the conversation on screen,
// and before them the ones the daemon has, which are asked for when the user is
// about to run out of pages; or else those of the page of shared media. It
// holds them only while the viewer is open, with the roles of `Chat` that a
// page needs and `about`, what is said of it.
//
// The one on show stays as it was when its message is deleted, or is not among
// the ones that are loaded after the daemon was away: nothing is taken from
// under the eyes of the user, nor shown with the words of another. It goes
// when the user is two pages away, where it is out of sight. Without its file
// there is nothing to look at, and it goes at once.
class Gallery : public QAbstractListModel
{
    Q_OBJECT
    // The message on show.
    Q_PROPERTY(QString shown READ shown WRITE setShown NOTIFY shownChanged)
public:
    Gallery(Link *link, Conversation *chat, QObject *parent = nullptr);

    // Where the message is in it now. It is -1, and nothing is held, when the
    // message is no picture or video. `of`: a list to show the pages of,
    // instead of those of the conversation.
    Q_INVOKABLE int open(const QString &message, MediaList *of = nullptr);
    Q_INVOKABLE void close();
    // Where a message is in it; -1 when it is not.
    Q_INVOKABLE int rowOf(const QString &message) const;
    Q_INVOKABLE QString messageAt(int row) const;
    // Asks for the file of a page, or stops asking.
    Q_INVOKABLE void touch(const QString &message);
    // As in `Conversation`; empty when its message is there no more.
    Q_INVOKABLE QVariantMap menuOf(const QString &message) const;

    QString shown() const { return shown_; }
    void setShown(const QString &message);

    int rowCount(const QModelIndex &parent = {}) const override;
    QVariant data(const QModelIndex &index, int role) const override;
    QHash<int, QByteArray> roleNames() const override;

Q_SIGNALS:
    void shownChanged();

private:
    using Item = Conversation::Item;
    // What a page needs, by role.
    using Page = QHash<int, QVariant>;

    void follow(const QAbstractListModel *model, const QList<Item> &items);
    // All there is to show, the newest first.
    QList<const Item *> sources() const;
    const Item *find(const QString &message) const;
    QVariant now(const Item &item, int role) const;
    bool isPage(const Item &item) const;
    // Puts in the messages that are new and takes out those that are gone.
    void sync();
    // Takes over what changed of a message; no roles are all of them. Returns
    // whether it came to be a page, or is none any more.
    bool refresh(const Item &item, const QList<int> &roles);
    void refreshAll();
    void lookBack();

    Conversation *chat_;
    // The ones from before the loaded messages.
    MediaList older_;
    MediaList *of_ = nullptr;
    QList<Page> pages_;
    // The one on show, and the one that was before it.
    QString shown_, before_;
    // The conversation was emptied, to be loaded again.
    bool waiting_ = false;
    // Whether the ones before the loaded messages were asked for.
    bool began_ = false;
};
