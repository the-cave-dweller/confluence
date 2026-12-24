// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#pragma once
#include <QJsonArray>
#include <QObject>
#include <QSet>
#include <QVariantList>

class Link;

// `Accounts` in QML: the linked accounts and what is wrong with them.
class Accounts : public QObject
{
    Q_OBJECT
    // [{id, name, detail, icon, locked}]
    Q_PROPERTY(QVariantList list READ list NOTIFY changed)
    Q_PROPERTY(bool empty READ empty NOTIFY changed)
    // A line over the chat list, empty when all is well.
    Q_PROPERTY(QString notice READ notice NOTIFY changed)
    Q_PROPERTY(QString noticeAction READ noticeAction NOTIFY changed)
    // The account whose history `noticeAction` unlocks; empty when it leads
    // to the list of accounts.
    Q_PROPERTY(QString noticeLocked READ noticeLocked NOTIFY changed)

public:
    explicit Accounts(Link *link, QObject *parent = nullptr);

    const QJsonArray &raw() const { return accounts_; }
    QJsonObject find(const QString &id) const;
    QVariantList list() const;
    bool empty() const { return accounts_.isEmpty(); }
    QString notice() const { return notice_; }
    QString noticeAction() const { return noticeAction_; }
    QString noticeLocked() const { return noticeLocked_; }

    // The list the daemon gave. An account it has reported since the
    // connection was made is newer than the list, and stays as it is.
    void replace(const QJsonArray &accounts);
    Q_INVOKABLE void remove(const QString &id);
    Q_INVOKABLE void unlock(const QString &id, const QString &recoveryKey);

Q_SIGNALS:
    void changed();
    void removed(const QString &id);
    void complaint(const QString &text);

private:
    void refresh();
    void act(const QJsonObject &request);

    Link *link_;
    QJsonArray accounts_;
    QSet<QString> reported_;
    QString notice_, noticeAction_, noticeLocked_;
};
