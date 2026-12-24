// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#pragma once
#include "Tabs.h"

#include <QAbstractListModel>
#include <QHash>
#include <QJsonArray>
#include <QJsonObject>
#include <QSet>
#include <QTimer>

class Accounts;
class Link;
class Settings;

using ChatKey = QPair<QString, QString>; // account, chat

// `Chats` in QML: the chats of the tab and the toggles the user chose, pinned
// ones first, then the most recent. A search looks in every network, and it
// alone finds archived ones. What is chosen is remembered in the settings.
class ChatList : public QAbstractListModel
{
    Q_OBJECT
    Q_PROPERTY(QString query MEMBER query_ WRITE setQuery NOTIFY queryChanged)
    // What stands in the place of the list: `loading` until the daemon has told
    // what there is, `away` when there is no daemon, `no-accounts`, `no-chats`,
    // `nothing` when a toggle hides every chat, or `list`.
    Q_PROPERTY(QString state READ state NOTIFY overviewChanged)

    // [{id, name, icon}], a tab for each network with chats after the one with
    // everything, whose id is empty. None with nothing to separate.
    Q_PROPERTY(QVariantList tabs MEMBER tabs_ NOTIFY tabsChanged)
    // [{id, name}], the accounts that share the tab, after all of them, whose
    // id is empty. None when only one has it.
    Q_PROPERTY(QVariantList sharing MEMBER sharing_ NOTIFY sharingChanged)
    // How many unread chats a tab has, by its id.
    Q_PROPERTY(QVariantMap counts MEMBER counts_ NOTIFY overviewChanged)
    // Whether there are enough chats for the toggles.
    Q_PROPERTY(bool toggles READ toggles NOTIFY overviewChanged)
    // Whether the rows carry the mark of their network.
    Q_PROPERTY(bool marked READ marked NOTIFY overviewChanged)

    // What is chosen. Only the user writes these: that is what is remembered,
    // and not where the program goes by itself.
    Q_PROPERTY(QString tab READ tab WRITE setTab NOTIFY overviewChanged)
    Q_PROPERTY(QString account READ account WRITE setAccount NOTIFY overviewChanged)
    Q_PROPERTY(bool unreadOnly READ unreadOnly WRITE setUnreadOnly NOTIFY overviewChanged)
    Q_PROPERTY(bool groupsOnly READ groupsOnly WRITE setGroupsOnly NOTIFY overviewChanged)
    // What to say when `state` is `nothing`, and the icon of the tab.
    Q_PROPERTY(QString nothing READ nothing NOTIFY overviewChanged)
    Q_PROPERTY(QString icon READ icon NOTIFY overviewChanged)

public:
    enum Role { AccountRole = Qt::UserRole + 1, ChatRole, NameRole, AvatarRole, PreviewRole, TimeRole, UnreadRole, MutedRole, PinnedRole,
        // The network it counts as: its id, icon and colour, empty while its
        // account is not known. `ViaRole` says through which account a bridged
        // one comes, where that is not plain to see.
        NetworkRole, NetworkIconRole, NetworkColorRole, ViaRole };

    // Without `settings` nothing is remembered.
    ChatList(Link *link, Accounts *accounts, Settings *settings = nullptr, QObject *parent = nullptr);

    int rowCount(const QModelIndex &parent = {}) const override;
    QVariant data(const QModelIndex &index, int role) const override;
    QHash<int, QByteArray> roleNames() const override;

    void setQuery(const QString &query);
    bool contains(const ChatKey &key) const { return all_.contains(key); }
    QJsonObject find(const ChatKey &key) const { return all_.value(key); }
    QList<QJsonObject> all() const { return all_.values(); }
    // The list the daemon gave. A chat it has reported since the connection was
    // made is newer than the list, and stays as it is.
    void replace(const QJsonArray &chats);
    // The daemon told which chats there are, or failed to.
    void setLoaded();
    // The times shown depend on what day it is.
    void refreshTimes();

    QString state() const;
    bool toggles() const { return overview_.hasToggles(); }
    bool marked() const { return overview_.marks(choice_, !query_.isEmpty()); }
    QString nothing() const { return choice_.nothing(); }
    QString icon() const;
    QString tab() const { return choice_.tab; }
    void setTab(const QString &tab);
    QString account() const { return choice_.account; }
    void setAccount(const QString &account);
    bool unreadOnly() const { return choice_.unread; }
    void setUnreadOnly(bool on);
    bool groupsOnly() const { return choice_.groups; }
    void setGroupsOnly(bool on);
    // Turns both toggles off.
    Q_INVOKABLE void showAll();
    // The user goes to the tab at a place, from zero, or to the one beside.
    Q_INVOKABLE void goTo(int place);
    Q_INVOKABLE void goBeside(bool forward);

    // Has the list show a chat that is opened from outside of it.
    void reveal(const ChatKey &key);
    // The chat that was opened last. It stays among the unread ones when it is
    // read by that, until the user chooses what to see again.
    void setOpened(const ChatKey &key);

    // How long the first lists wait for the settings, which say what is shown
    // of them: the daemon looks for programs before it tells those. Tests
    // shorten it.
    static inline int settingsMs = 1'000;

Q_SIGNALS:
    void queryChanged();
    void overviewChanged();
    void tabsChanged();
    void sharingChanged();
    // The user chose something else to see.
    void chosen();
    void updated(const QJsonObject &chat);
    void removed(const ChatKey &key);

private:
    QString networkOf(const QJsonObject &chat) const;
    QString via(const QJsonObject &chat) const;
    bool shows(const QJsonObject &chat) const;
    bool before(const QJsonObject &a, const QJsonObject &b) const;
    void put(const QJsonObject &chat);
    void remove(const ChatKey &key);
    // Puts a chat in its place among those shown, or takes it out.
    void place(const ChatKey &key);
    // Works out which chats are shown. Without a change the rows stay, unless
    // what is in them is `other`.
    void rebuild(bool other);
    void say(const QList<int> &roles);

    bool loaded() const;
    void awaitSettings();
    void choose(const Choice &next);
    void restore();
    // Works out what there is to choose from, and what is left of the choice.
    void settle(bool other = false);
    void publish();

    Link *link_;
    Accounts *accounts_;
    Settings *settings_;
    QHash<ChatKey, QJsonObject> all_;
    // An account that was removed is here without a chat.
    QSet<ChatKey> reported_;
    QList<ChatKey> shown_;
    QString query_;

    Overview overview_;
    Choice choice_;
    // The one remembered, while the lists that say whether its tab is there
    // are not in. What is on screen meanwhile is as much of it as can be seen
    // to be chosen.
    std::optional<Choice> later_;
    // What the settings hold, once that is known. The choice on screen can be
    // another, where the program went by itself.
    std::optional<Choice> kept_;
    // Whether the choice is no longer the one the program starts with: the one
    // remembered is there, or the user chose already.
    bool chosen_ = false;
    bool loaded_ = false;
    // The daemon has no settings, and what is shown may have changed with the
    // accounts.
    bool forgetful_ = false, recheck_ = false;
    ChatKey opened_;
    // Once for all that is told until then, and the wait for the settings.
    QTimer stale_, wait_;

    // As they were published the last time.
    QVariantList tabs_, sharing_;
    QVariantMap counts_;
};
