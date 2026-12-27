// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#include "Settings.h"

#include "Explain.h"
#include "Link.h"
#include "Log.h"

namespace {

const QString FEATURE = QStringLiteral("settings");

// What becomes of `settings` with `changes`, as the daemon does it: null takes
// a key away.
QJsonObject merged(QJsonObject settings, const QJsonObject &changes)
{
    for (auto change = changes.begin(); change != changes.end(); ++change) {
        const QString key = change.key();
        if (change->isObject())
            settings[key] = merged(settings[key].toObject(), change->toObject());
        else if (change->isNull())
            settings.remove(key);
        else
            settings[key] = *change;
    }
    return settings;
}

} // namespace

Settings::Settings(Link *link, QObject *parent)
    : QObject(parent)
    , link_(link)
{
    connect(link, &Link::upChanged, this, [this] { take({}); });
    connect(link, &Link::greeted, this, [this] {
        hint();
        ask();
    });
    connect(link, &Link::event, this, [this](const QJsonObject &event) {
        if (event["event"].toString() == QLatin1String("settings"))
            take(event);
    });
}

void Settings::ask()
{
    if (!link_->has(FEATURE))
        return;
    link_->request({{"method", "get_settings"}}, this, [this](const QJsonObject &reply, const QString &error) {
        if (error.isEmpty())
            take(reply);
        else
            qCWarning(LOG) << "[settings] asking for them:" << error;
    });
}

void Settings::take(const QJsonObject &told)
{
    inForce_ = told["settings"].toObject();
    status_ = told["status"].toObject();
    // Nothing is left to be done without a daemon.
    if (inForce_.isEmpty())
        waiting_.clear();
    show();
}

void Settings::show()
{
    values_ = inForce_;
    // Before they are told there is nothing to change.
    if (known())
        for (const Change &change : std::as_const(waiting_))
            values_ = merged(values_, change.changes);
    Q_EMIT changed();
}

QStringList Settings::parts(const QString &name)
{
    for (const QLatin1String each : {QLatin1String("notifications.accounts."), QLatin1String("accounts.connect."), QLatin1String("calls.rotation.")})
        if (name.startsWith(each))
            return each.toString().chopped(1).split(QLatin1Char('.')) << name.sliced(each.size());
    return name.split(QLatin1Char('.'));
}

QJsonValue Settings::at(const QString &name) const
{
    QJsonValue at = values_;
    const QStringList path = parts(name);
    for (const QString &key : path)
        at = at[key];
    return at;
}

QVariant Settings::value(const QString &name) const
{
    return at(name).toVariant();
}

void Settings::set(const QString &name, const QJsonValue &value)
{
    if (known() && at(name) == value) {
        Q_EMIT changed();
        return;
    }
    QStringList path = parts(name);
    QJsonObject changes{{path.takeLast(), value}};
    while (!path.isEmpty())
        changes = {{path.takeLast(), changes}};
    change({changes, false});
}

void Settings::remember(const QString &group, const QJsonObject &values)
{
    change({{{group, values}}, true});
}

// The others are not sent, so that two interfaces, or one that knows fewer of
// them than the daemon, cannot undo what they did not mean to touch.
void Settings::change(const Change &change)
{
    if (!link_->has(FEATURE)) {
        Q_EMIT changed();
        return;
    }
    waiting_.append(change);
    show();
    next();
}

// One after the other: each answer holds all the settings, and those of the
// changes behind it are not in it yet.
void Settings::next()
{
    if (asking_ || waiting_.isEmpty())
        return;
    asking_ = true;
    link_->request({{"method", "set_settings"}, {"changes", waiting_.first().changes}}, this, [this](const QJsonObject &reply, const QString &error) {
        asking_ = false;
        const Change change = waiting_.isEmpty() ? Change{} : waiting_.takeFirst();
        if (error.isEmpty()) {
            take(reply);
        } else {
            // One word about it is enough.
            if (!link_->up())
                waiting_.clear();
            // What there was is still in force: the controls go back to it.
            show();
            const QString told = explain(error, "Could not save the settings");
            if (!change.quietly)
                Q_EMIT toast(told);
        }
        next();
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

void Settings::chooseWhatsapp(const QString &mode)
{
    chooseRoute({{"whatsapp", mode}});
}

void Settings::chooseNativeChats(bool chats)
{
    chooseRoute({{"whatsapp", "arton"}, {"whatsapp_chats", chats}});
}

void Settings::chooseRoute(const QJsonObject &accounts)
{
    if (!link_->has(QStringLiteral("whatsapp_mode"))) {
        Q_EMIT whatsappChoice(false);
        return;
    }
    const QJsonObject changes{{"accounts", accounts}};
    link_->request({{"method", "set_settings"}, {"changes", changes}}, this, [this](const QJsonObject &reply, const QString &error) {
        if (error.isEmpty())
            take(reply);
        else
            Q_EMIT toast(explain(error, "Could not save the settings"));
        Q_EMIT whatsappChoice(error.isEmpty());
    });
}
