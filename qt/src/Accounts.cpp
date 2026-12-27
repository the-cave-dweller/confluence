// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#include "Accounts.h"

#include "Explain.h"
#include "Link.h"
#include "Networks.h"
#include "Texts.h"

#include <QJsonObject>

Lamp Lamp::of(const QJsonObject &account, bool paused)
{
    if (paused)
        return {QStringLiteral("off"), text("Paused")};
    const QString state = account["state"]["state"].toString();
    if (state == QLatin1String("online"))
        return {QStringLiteral("well"), text("Online")};
    if (state == QLatin1String("connecting"))
        return {QStringLiteral("trying"), text("Connecting…")};
    if (state == QLatin1String("needs_login"))
        return {QStringLiteral("failed"), text("Needs to be linked again")};
    // The whole of it is on the page of the account.
    if (state == QLatin1String("error"))
        return {QStringLiteral("failed"), text("Error")};
    return {QStringLiteral("off"), text("Offline")};
}

// Through an account that is not connected nothing is, whatever was told last.
Lamp Lamp::ofBridge(const QJsonObject &bridge, const QJsonObject &account, bool paused)
{
    const QString state = account["state"]["state"].toString();
    if (paused || (state != QLatin1String("online") && state != QLatin1String("connecting")))
        return {QStringLiteral("off"), text("Offline")};
    if (bridge["connected"].toBool())
        return {QStringLiteral("well"), text("Online")};
    return {QStringLiteral("failed"), text("Offline")};
}

Accounts::Accounts(Link *link, QObject *parent)
    : QObject(parent)
    , link_(link)
{
    connect(link, &Link::upChanged, this, [this] {
        reported_.clear();
        refresh();
    });
    connect(link, &Link::greeted, this, &Accounts::refresh);
    connect(link, &Link::event, this, [this](const QJsonObject &event) {
        const QString kind = event["event"].toString();
        if (kind == QLatin1String("account")) {
            const QJsonObject account = event["account"].toObject();
            reported_.insert(account["id"].toString());
            qsizetype at = 0;
            while (at < accounts_.size() && accounts_[at].toObject()["id"] != account["id"])
                ++at;
            if (at < accounts_.size())
                accounts_[at] = account;
            else
                accounts_.append(account);
            refresh();
        } else if (kind == QLatin1String("account_removed")) {
            reported_.insert(event["account"].toString());
            for (qsizetype i = accounts_.size(); i-- > 0;)
                if (accounts_[i].toObject()["id"] == event["account"])
                    accounts_.removeAt(i);
            Q_EMIT removed(event["account"].toString());
            refresh();
        }
    });
    refresh();
}

QJsonObject Accounts::find(const QString &id) const
{
    for (const QJsonValue &a : accounts_)
        if (a["id"].toString() == id)
            return a.toObject();
    return {};
}

bool Accounts::unreachable() const
{
    return !link_->up();
}

void Accounts::setLoaded()
{
    if (std::exchange(loaded_, true))
        return;
    Q_EMIT changed();
}

void Accounts::replace(const QJsonArray &accounts)
{
    loaded_ = true;
    QJsonArray all;
    QSet<QString> newer = reported_;
    for (const QJsonValue &account : accounts) {
        const QString id = account["id"].toString();
        // Empty for one that was removed.
        const QJsonObject now = newer.remove(id) ? find(id) : account.toObject();
        if (!now.isEmpty())
            all.append(now);
    }
    for (const QJsonValue &account : std::as_const(accounts_))
        if (newer.contains(account["id"].toString()))
            all.append(account);
    accounts_ = all;
    refresh();
}

void Accounts::refresh()
{
    notice_.clear();
    noticeAction_.clear();
    noticeLocked_.clear();
    QString relink, locked, error;
    QSet<QString> unlinked;
    for (const QJsonValue &a : std::as_const(accounts_)) {
        const QJsonObject state = a["state"].toObject();
        const bool needsLogin = state["state"].toString() == QLatin1String("needs_login");
        if (needsLogin)
            unlinked.insert(a["id"].toString());
        if (relink.isEmpty() && needsLogin && !relinkSeen_.contains(a["id"].toString()))
            relink = a["label"].toString();
        if (locked.isEmpty() && a["needs_verification"].toBool())
            locked = a["id"].toString();
        if (error.isEmpty() && state["state"].toString() == QLatin1String("error"))
            error = networks::shortName(a.toObject(), accounts_);
    }
    // One that is linked, or gone, is told of when it happens again.
    relinkSeen_.intersect(unlinked);
    // What is known of the accounts is of when the daemon was there.
    trouble_ = link_->up() ? Trouble::of(accounts_) : Trouble();
    if (unreachable()) {
        notice_ = text("Background service not reachable");
    } else if (link_->foreign()) {
        notice_ = text("The background service is from another version of Confluence. Restart it or the device.");
    } else if (!relink.isEmpty()) {
        notice_ = relink + QStringLiteral(" · ") + text("Needs to be linked again");
        noticeAction_ = text("Accounts");
    } else if (!locked.isEmpty()) {
        notice_ = text("Encrypted history is locked");
        noticeAction_ = text("Unlock");
        noticeLocked_ = locked;
    } else if (!error.isEmpty()) {
        // What it is stands on its page.
        notice_ = textWith("Problem with {}", error);
        noticeAction_ = text("Accounts");
    }
    Q_EMIT changed();
}

void Accounts::act(const QJsonObject &request, const QString &action, const std::function<void()> &done)
{
    link_->request(request, this, [this, action, done](const QJsonObject &, const QString &error) {
        if (!error.isEmpty())
            Q_EMIT complaint(explain(error, action));
        if (done)
            done();
    });
}

void Accounts::relinkSeen()
{
    for (const QJsonValue &a : std::as_const(accounts_))
        if (a["state"]["state"].toString() == QLatin1String("needs_login"))
            relinkSeen_.insert(a["id"].toString());
    refresh();
}

void Accounts::remove(const QString &id)
{
    if (leaving_.contains(id))
        return;
    leaving_.append(id);
    Q_EMIT changed();
    act({{"method", "remove_account"}, {"account", id}}, QT_TR_NOOP("Could not remove the account"), [this, id] {
        leaving_.removeAll(id);
        Q_EMIT changed();
    });
}

void Accounts::reconnect(const QString &id)
{
    act({{"method", "reconnect_account"}, {"account", id}}, QT_TR_NOOP("Could not connect the account"));
}

void Accounts::unlock(const QString &id, const QString &recoveryKey)
{
    if (const QString key = recoveryKey.trimmed(); !key.isEmpty())
        act({{"method", "verify"}, {"account", id}, {"recovery_key", key}}, QT_TR_NOOP("Could not unlock the messages"));
}
