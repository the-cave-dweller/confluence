// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#include "Library.h"

#include "Accounts.h"
#include "Link.h"
#include "Log.h"
#include "Networks.h"
#include "Texts.h"

#include <QJsonArray>
#include <memory>

namespace {

QString path(const QUrl &url)
{
    return url.isLocalFile() ? url.toLocalFile() : QString();
}

} // namespace

Library::Library(Link *link, Accounts *accounts, QObject *parent)
    : QObject(parent)
    , link_(link)
    , accounts_(accounts)
{
    connect(link, &Link::event, this, [this](const QJsonObject &event) {
        const QString kind = event["event"].toString();
        if (kind == QLatin1String("stickers") && wanted_) {
            reload();
        } else if (kind == QLatin1String("sticker_sync")) {
            sync_ = event["status"].toObject();
            Q_EMIT syncChanged();
        }
    });
    connect(link, &Link::upChanged, this, [this](bool up) {
        reloading_ = stale_ = false;
        if (up && wanted_)
            reload();
    });
    connect(accounts, &Accounts::changed, this, [this] {
        if (wanted_)
            Q_EMIT changed();
        Q_EMIT syncChanged();
    });
}

void Library::ensureLoaded()
{
    if (!std::exchange(wanted_, true))
        reload();
}

void Library::reload()
{
    if (reloading_) {
        // One more after this one covers any number of changes.
        stale_ = true;
        return;
    }
    reloading_ = true;
    link_->request({{"method", "list_stickers"}}, this, [this](const QJsonObject &reply, const QString &error) {
        reloading_ = false;
        if (std::exchange(stale_, false)) {
            reload();
            return;
        }
        if (!error.isEmpty()) {
            Q_EMIT toast(daemonText(error));
            return;
        }
        all_.clear();
        const QJsonArray stickers = reply["stickers"].toArray();
        for (const QJsonValue &s : stickers)
            all_.append({s["id"].toString(), s["path"].toString(), s["pack"].toString(), s["favorite"].toBool(), s["animated"].toBool(),
                s["last_used"].toInteger(), s["keywords"].toVariant().toStringList(), s["networks"].toVariant().toStringList()});
        Q_EMIT changed();
    });
}

void Library::readSync()
{
    sync({{"method", "sticker_sync_status"}});
}

void Library::sync(const QJsonObject &request)
{
    link_->request(request, this, [this](const QJsonObject &reply, const QString &error) {
        if (error.isEmpty())
            sync_ = reply["status"].toObject();
        else
            Q_EMIT toast(daemonText(error));
        Q_EMIT syncChanged();
    });
}

void Library::setSync(bool on)
{
    sync({{"method", "set_sticker_sync"}, {"enabled", on}});
}

void Library::undoSync()
{
    sync({{"method", "undo_sticker_sync"}});
}

int Library::syncCopies() const
{
    return sync_["running"].toBool() ? 0 : sync_["copied"].toInt();
}

QString Library::syncText() const
{
    int left = 0;
    QStringList missing;
    const QJsonArray pending = sync_["pending"].toArray();
    for (const QJsonValue &p : pending) {
        if (const int count = p["count"].toInt(); count > 0) {
            left += count;
            missing.append(QStringLiteral("%1 %2").arg(networks::nameFor(p["network"].toString(), accounts_->raw())).arg(count));
        }
    }
    QString out;
    if (sync_["running"].toBool())
        out = textWith("Copying… {} left", QString::number(left));
    else if (left == 0)
        out = syncOn() ? text("Up to date") : text("Every network already has every sticker");
    else
        out = textWith("Missing: {}", missing.join(QStringLiteral(", ")));
    if (const int failed = sync_["failed"].toInt(); failed > 0)
        out += QStringLiteral(" · ") + textWith("{} could not be copied", QString::number(failed));
    return out;
}

QString Library::syncPlan() const
{
    QStringList lines;
    const QJsonArray pending = sync_["pending"].toArray();
    for (const QJsonValue &p : pending)
        if (const int count = p["count"].toInt(); count > 0)
            lines.append(QStringLiteral("%1: %2").arg(networks::nameFor(p["network"].toString(), accounts_->raw())).arg(count));
    if (lines.isEmpty())
        lines.append(text("Nothing is missing right now."));
    else
        lines.prepend(text("Stickers that will be copied:"));
    return lines.join(QLatin1Char('\n')) + QStringLiteral("\n\n")
        + text("From then on new stickers are copied on their own, each only once. On networks without packs of your own the copies show among your favourites.");
}

void Library::setFavorite(const QString &sticker, bool favorite)
{
    link_->send({{"method", "set_sticker_favorite"}, {"sticker", sticker}, {"favorite", favorite}});
}

void Library::saveIn(const QString &sticker, const QString &network)
{
    link_->send({{"method", "file_sticker"}, {"sticker", sticker}, {"network", network}, {"favorite", true}});
}

void Library::remove(const QString &sticker)
{
    link_->send({{"method", "remove_sticker"}, {"sticker", sticker}});
}

void Library::importFrom(const QList<QUrl> &places)
{
    QStringList paths;
    for (const QUrl &place : places)
        if (const QString file = path(place); !file.isEmpty())
            paths.append(file);
    if (!paths.isEmpty())
        importNext(paths, 0, false);
}

void Library::importNext(QStringList paths, int total, bool failed)
{
    if (paths.isEmpty()) {
        Q_EMIT toast(total > 0 ? textWith("Stickers added: {}", QString::number(total))
                : failed       ? text("Could not import the stickers")
                               : text("No stickers found there"));
        return;
    }
    const QString next = paths.takeFirst();
    link_->request({{"method", "import_stickers"}, {"path", next}}, this, [=, this](const QJsonObject &reply, const QString &error) {
        if (!error.isEmpty())
            qCWarning(LOG) << "[stickers] importing:" << error;
        importNext(paths, total + reply["count"].toInt(), failed || !error.isEmpty());
    });
}

void Library::exportTo(const QStringList &stickers, const QUrl &file)
{
    const QString to = path(file);
    if (to.isEmpty() || stickers.isEmpty())
        return;
    link_->request({{"method", "export_stickers"}, {"stickers", QJsonArray::fromStringList(stickers)}, {"path", to}}, this,
        [this](const QJsonObject &reply, const QString &error) {
            if (!error.isEmpty())
                qCWarning(LOG) << "[stickers] exporting:" << error;
            Q_EMIT toast(error.isEmpty() ? textWith("Stickers exported: {}", QString::number(reply["count"].toInt()))
                                         : text("Could not export the stickers"));
        });
}

void Library::applyToAll(const QStringList &stickers, const QString &method, const QString &network)
{
    if (stickers.isEmpty())
        return;
    struct Tally {
        qsizetype left;
        int failed = 0;
    };
    auto tally = std::make_shared<Tally>(Tally{stickers.size()});
    for (const QString &sticker : stickers) {
        QJsonObject request{{"method", method}, {"sticker", sticker}};
        if (!network.isEmpty())
            request["network"] = network;
        if (method == QLatin1String("file_sticker"))
            request["favorite"] = false;
        link_->request(request, this, [this, tally](const QJsonObject &, const QString &error) {
            if (!error.isEmpty()) {
                qCWarning(LOG) << "[stickers] managing:" << error;
                ++tally->failed;
            }
            if (--tally->left > 0)
                return;
            if (tally->failed > 0)
                Q_EMIT toast(textWith("{} stickers could not be changed", QString::number(tally->failed)));
            reload();
            readSync();
        });
    }
}
