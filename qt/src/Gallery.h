// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#pragma once
#include <QAbstractListModel>
#include <QHash>
#include <QList>

class Conversation;

// `Gallery` in QML: the pages of the viewer, which are the pictures and videos
// among the loaded messages of the conversation on screen, the newest first.
// It holds them only while the viewer is open, with the roles of `Chat` that a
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
    explicit Gallery(Conversation *chat, QObject *parent = nullptr);

    // Where the message is in it now. It is -1, and nothing is held, when the
    // message is no picture or video.
    Q_INVOKABLE int open(const QString &message);
    Q_INVOKABLE void close();
    // Where a message is in it; -1 when it is not.
    Q_INVOKABLE int rowOf(const QString &message) const;
    Q_INVOKABLE QString messageAt(int row) const;

    QString shown() const { return shown_; }
    void setShown(const QString &message);

    int rowCount(const QModelIndex &parent = {}) const override;
    QVariant data(const QModelIndex &index, int role) const override;
    QHash<int, QByteArray> roleNames() const override;

Q_SIGNALS:
    void shownChanged();

private:
    // What a page needs, by role.
    using Page = QHash<int, QVariant>;

    // What the conversation has at one of its rows.
    QVariant now(int row, int role) const;
    bool isPage(int row) const;
    // Puts in the messages that are new and takes out those that are gone.
    void sync();
    // Takes over what changed in some rows of the conversation; no roles are
    // all of them.
    void refresh(int first, int last, const QList<int> &roles);

    Conversation *chat_;
    QList<Page> pages_;
    // The one on show, and the one that was before it.
    QString shown_, before_;
    // The conversation was emptied, to be loaded again.
    bool waiting_ = false;
};
