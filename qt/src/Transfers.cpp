// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#include "Transfers.h"

#include "Link.h"
#include "Log.h"

#include <QJsonArray>

Transfers::Transfers(Link *link, QObject *parent)
    : QObject(parent)
    , link_(link)
{
    connect(link, &Link::upChanged, this, [this] {
        // Whatever the last connection told is over.
        alive_.clear();
        Q_EMIT replaced();
    });
    connect(link, &Link::greeted, this, [this] {
        // What can be done with a message depends on it, too.
        Q_EMIT replaced();
        if (!known())
            return;
        link_->request({{"method", "list_transfers"}}, this, [this](const QJsonObject &reply, const QString &error) {
            if (!error.isEmpty()) {
                qCWarning(LOG) << "[media] asking for the transfers:" << error;
                return;
            }
            alive_.clear();
            const QJsonArray all = reply["transfers"].toArray();
            for (const QJsonValue &transfer : all)
                take(transfer.toObject());
            Q_EMIT replaced();
        });
    });
    connect(link, &Link::event, this, [this](const QJsonObject &event) {
        if (event["event"].toString() != QLatin1String("transfer"))
            return;
        const QJsonObject transfer = event["transfer"].toObject();
        take(transfer);
        Q_EMIT changed(transfer["account"].toString(), transfer["chat"].toString(), transfer["message"].toString());
    });
}

bool Transfers::known() const
{
    return link_->has(QStringLiteral("transfers"));
}

void Transfers::take(const QJsonObject &transfer)
{
    const QString state = transfer["state"].toString();
    // The daemon says once how one ended, and forgets it.
    if (state == QLatin1String("waiting") || state == QLatin1String("running"))
        alive_.insert(keyOf(transfer), transfer);
    else
        alive_.remove(keyOf(transfer));
}

void Transfers::renamed(const QPair<QString, QString> &old, const QPair<QString, QString> &now)
{
    const QList<QJsonObject> all = alive_.values();
    for (QJsonObject transfer : all) {
        if (!transfer["upload"].toBool() || transfer["account"].toString() != old.first || transfer["chat"].toString() != old.second)
            continue;
        alive_.remove(keyOf(transfer));
        transfer["chat"] = now.second;
        alive_.insert(keyOf(transfer), transfer);
    }
}

void Transfers::cancel(const QString &account, const QString &chat, const QString &message)
{
    if (known())
        link_->send({{"method", "cancel_transfer"}, {"account", account}, {"chat", chat}, {"message", message}});
}
