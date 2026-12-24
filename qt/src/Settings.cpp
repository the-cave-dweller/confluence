// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#include "Settings.h"

#include "Link.h"
#include "Log.h"
#include "Texts.h"

namespace {

const QString FEATURE = QStringLiteral("settings");

} // namespace

Settings::Settings(Link *link, QObject *parent)
    : QObject(parent)
    , link_(link)
{
    connect(link, &Link::upChanged, this, [this] { take({}); });
    connect(link, &Link::greeted, this, [this] {
        if (!link_->has(FEATURE))
            return;
        hint();
        link_->request({{"method", "get_settings"}}, this, [this](const QJsonObject &reply, const QString &error) {
            if (error.isEmpty())
                take(reply);
            else
                qCWarning(LOG) << "[settings] asking for them:" << error;
        });
    });
    connect(link, &Link::event, this, [this](const QJsonObject &event) {
        if (event["event"].toString() == QLatin1String("settings"))
            take(event);
    });
}

void Settings::take(const QJsonObject &told)
{
    values_ = told["settings"].toObject();
    status_ = told["status"].toObject();
    Q_EMIT changed();
}

QVariant Settings::value(const QString &name) const
{
    QJsonValue at = values_;
    const QStringList path = name.split(QLatin1Char('.'));
    for (const QString &key : path)
        at = at[key];
    return at.toVariant();
}

void Settings::set(const QString &name, const QJsonValue &value)
{
    QStringList path = name.split(QLatin1Char('.'));
    QJsonObject changes{{path.takeLast(), value}};
    while (!path.isEmpty())
        changes = {{path.takeLast(), changes}};
    change(changes, false);
}

void Settings::remember(const QString &group, const QJsonObject &values)
{
    change({{group, values}}, true);
}

// The others are not sent, so that two interfaces, or one that knows fewer of
// them than the daemon, cannot undo what they did not mean to touch.
void Settings::change(const QJsonObject &changes, bool quietly)
{
    if (!link_->has(FEATURE)) {
        Q_EMIT changed();
        return;
    }
    link_->request({{"method", "set_settings"}, {"changes", changes}}, this, [this, quietly](const QJsonObject &reply, const QString &error) {
        if (error.isEmpty()) {
            take(reply);
            return;
        }
        qCWarning(LOG) << "[settings] changing them:" << error;
        // What there was is still in force: the controls go back to it.
        Q_EMIT changed();
        if (!quietly)
            Q_EMIT toast(daemonText(error));
    });
}

void Settings::setMetered(bool metered)
{
    if (metered_ == metered)
        return;
    metered_ = metered;
    hint();
}

void Settings::hint()
{
    if (metered_ && link_->has(FEATURE))
        link_->send({{"method", "network_hint"}, {"metered", *metered_}});
}
