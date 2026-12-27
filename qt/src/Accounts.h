// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#pragma once
#include "Tabs.h"

#include <QJsonArray>
#include <QObject>
#include <QSet>
#include <QStringList>
#include <functional>

class Link;

// How an account, or a network behind it, is doing: the colour of a dot and a
// word beside it.
struct Lamp {
    // `well`, `trying`, `failed` or `off`.
    QString light;
    QString word;
    bool operator==(const Lamp &) const = default;

    // `paused` is what the user chose, whatever its last connection said.
    static Lamp of(const QJsonObject &account, bool paused);
    static Lamp ofBridge(const QJsonObject &bridge, const QJsonObject &account, bool paused);
};

// `Accounts` in QML: the linked accounts and what is wrong with them.
class Accounts : public QObject
{
    Q_OBJECT
    Q_PROPERTY(bool empty READ empty NOTIFY changed)
    // What the header says of the connections, empty while all is well: what
    // is wrong, and with which of them unless it is with all.
    Q_PROPERTY(QString trouble READ trouble NOTIFY changed)
    Q_PROPERTY(QString troubled READ troubled NOTIFY changed)
    // A line over the chat list, empty when all is well.
    Q_PROPERTY(QString notice READ notice NOTIFY changed)
    Q_PROPERTY(QString noticeAction READ noticeAction NOTIFY changed)
    // The account whose history `noticeAction` unlocks; empty when it leads
    // to the list of accounts.
    Q_PROPERTY(QString noticeLocked READ noticeLocked NOTIFY changed)
    // Whether the line only says that the daemon is not there.
    Q_PROPERTY(bool unreachable READ unreachable NOTIFY changed)
    // The ids of those that are being removed: the server may take its time to
    // sign one out.
    Q_PROPERTY(QStringList leaving MEMBER leaving_ NOTIFY changed)

public:
    explicit Accounts(Link *link, QObject *parent = nullptr);

    const QJsonArray &raw() const { return accounts_; }
    QJsonObject find(const QString &id) const;
    bool empty() const { return accounts_.isEmpty(); }
    QString trouble() const { return trouble_.state; }
    QString troubled() const { return trouble_.names; }
    bool unreachable() const;
    QString notice() const { return notice_; }
    QString noticeAction() const { return noticeAction_; }
    QString noticeLocked() const { return noticeLocked_; }

    // The list the daemon gave. An account it has reported since the
    // connection was made is newer than the list, and stays as it is.
    void replace(const QJsonArray &accounts);
    // Whether the daemon told which accounts there are, or failed to. Before
    // that, none does not mean that there is none.
    bool loaded() const { return loaded_; }
    void setLoaded();
    Q_INVOKABLE void remove(const QString &id);
    // The user went to the accounts from the notice that one needs to be
    // linked again: it is not said again, until it happens again.
    Q_INVOKABLE void relinkSeen();
    Q_INVOKABLE void unlock(const QString &id, const QString &recoveryKey);
    // What comes of it is told as a state of the account.
    Q_INVOKABLE void reconnect(const QString &id);

Q_SIGNALS:
    void changed();
    void removed(const QString &id);
    void complaint(const QString &text);

private:
    void refresh();
    // `action`: the sentence for what was not done, see `explain`.
    void act(const QJsonObject &request, const QString &action, const std::function<void()> &done = {});

    Link *link_;
    QJsonArray accounts_;
    QSet<QString> reported_;
    QStringList leaving_;
    QString notice_, noticeAction_, noticeLocked_;
    QSet<QString> relinkSeen_;
    Trouble trouble_;
    bool loaded_ = false;
};
