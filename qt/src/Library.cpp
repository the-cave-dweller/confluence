// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#include "Library.h"

#include "Accounts.h"
#include "Explain.h"
#include "Link.h"
#include "Log.h"
#include "Networks.h"
#include "Settings.h"
#include "Texts.h"

#include <QJsonArray>
#include <memory>

namespace {

QString path(const QUrl &url)
{
    return url.isLocalFile() ? url.toLocalFile() : QString();
}

QList<StickerPack> packsOf(const QJsonObject &reply)
{
    QList<StickerPack> packs;
    const QJsonArray told = reply["packs"].toArray();
    for (const QJsonValue &p : told) {
        StickerPack pack{p["id"].toString(), p["title"].toString(), p["short_name"].toString(), p["origin"].toString(), p["folder"].toString(), p["kind"].toString(),
            p["icon"].toString(), p["count"].toInt(), p["have"].toInt(), p["archived"].toBool()};
        pack.hasAlias = p["original_title"].isString();
        const QJsonArray on = p["on"].toArray();
        for (const QJsonValue &o : on)
            pack.on.append({o["network"].toString(), o["state"].toString(), o["reason"].toString(), o["count"].toInt(), o["waiting"].toInt()});
        packs.append(pack);
    }
    return packs;
}

QList<StickerFolder> foldersOf(const QJsonObject &reply)
{
    QList<StickerFolder> folders;
    const QJsonArray told = reply["folders"].toArray();
    for (const QJsonValue &f : told)
        folders.append({f["id"].toString(), f["name"].toString(), f["position"].toInt(), f["fixed"].toBool()});
    return folders;
}

// How long it waits before it asks again for what changed while it was
// answered: while stickers are copied something changes all the time.
constexpr int PAUSE = 500;

} // namespace

Library::Library(Link *link, Accounts *accounts, Settings *settings, QObject *parent)
    : QObject(parent)
    , link_(link)
    , accounts_(accounts)
    , settings_(settings)
{
    connect(link, &Link::event, this, [this](const QJsonObject &event) {
        const QString kind = event["event"].toString();
        if (kind == QLatin1String("stickers") || kind == QLatin1String("sticker_packs"))
            renew();
        else if (kind == QLatin1String("sticker_sync"))
            setStatus(event["status"].toObject());
    });
    connect(link, &Link::upChanged, this, [this] {
        reloading_ = stale_ = false;
        pause_.stop();
    });
    // What changes from here on may not be in the next answer.
    pause_.setSingleShot(true);
    pause_.setInterval(PAUSE);
    connect(&pause_, &QTimer::timeout, this, [this] {
        reloading_ = stale_ = false;
        renew();
    });
    // Only now it is known whether there are packs.
    connect(link, &Link::greeted, this, [this] {
        groupable_ = link_->has(QStringLiteral("packs")) && link_->has(QStringLiteral("settings"));
        follow();
        Q_EMIT groupingChanged();
        Q_EMIT cameBack();
        renew();
    });
    connect(accounts, &Accounts::changed, this, [this] {
        if (wanted_)
            Q_EMIT changed();
        Q_EMIT syncChanged();
    });
    connect(settings, &Settings::changed, this, &Library::follow);
    follow();
}

// The grouping may be chosen somewhere else. Out of reach of the daemon it is
// the one there was.
void Library::follow()
{
    const QString mode = settings_->value(QStringLiteral("accounts.whatsapp")).toString();
    const bool direct = !link_->has(QStringLiteral("whatsapp_mode")) || mode == QLatin1String("bridge");
    const bool native = mode == QLatin1String("arton");
    if (direct_ != direct || native_ != native) {
        direct_ = direct;
        native_ = native;
        if (wanted_)
            Q_EMIT changed();
    }
    const QString now = settings_->value(QStringLiteral("stickers.grouping")).toString();
    if (now.isEmpty() || now == grouping_)
        return;
    grouping_ = now;
    Q_EMIT groupingChanged();
}

// Keep saved sessions visible in settings without offering inactive sync targets.
QJsonArray Library::stickerAccounts() const
{
    QJsonArray accounts = accounts_->raw();
    for (qsizetype i = accounts.size(); i > 0; --i) {
        const QJsonObject account = accounts.at(i - 1).toObject();
        // The one in ARTON takes packs, whether or not its chats are here.
        if (account["protocol"].toString() == QLatin1String("whatsapp") && !(networks::isNative(account) ? native_ : direct_))
            accounts.removeAt(i - 1);
    }
    return accounts;
}

void Library::setGrouping(const QString &grouping)
{
    // It shows at once, and goes back by itself if the daemon does not take it.
    settings_->set(QStringLiteral("stickers.grouping"), grouping);
}

QVariantList Library::greetings() const
{
    QVariantList out;
    for (const Sticker &sticker : all())
        if (sticker.favorite && out.size() < 3)
            out.append(QVariantMap{{"id", sticker.id}, {"path", sticker.path}, {"animated", sticker.animated}});
    return out;
}

void Library::look(QObject *who, bool looks)
{
    if (!looks) {
        lookers_.remove(who);
        disconnect(who, &QObject::destroyed, this, nullptr);
        return;
    }
    if (!lookers_.contains(who)) {
        lookers_.insert(who);
        connect(who, &QObject::destroyed, this, [this, who] { lookers_.remove(who); });
    }
    if (!std::exchange(wanted_, true) || dirty_)
        reload();
}

void Library::renew()
{
    dirty_ = true;
    if (wanted_ && !lookers_.isEmpty())
        reload();
}

void Library::reload()
{
    if (reloading_) {
        // One more after this one covers any number of changes.
        stale_ = true;
        return;
    }
    // Not before it is known what the daemon can do.
    if (!link_->features()) {
        dirty_ = true;
        return;
    }
    dirty_ = false;
    reloading_ = true;
    const auto stickers = [this](std::optional<QList<StickerPack>> packs, QList<StickerFolder> folders) {
        link_->request({{"method", "list_stickers"}}, this, [this, packs = std::move(packs), folders = std::move(folders)](const QJsonObject &reply, const QString &error) {
            if (!error.isEmpty()) {
                took(error);
                return;
            }
            // Also when it is no longer the last word: that may take long to
            // come.
            stock_ = {{}, packs, folders, true};
            const QJsonArray told = reply["stickers"].toArray();
            for (const QJsonValue &s : told)
                stock_.stickers.append({s["id"].toString(), s["path"].toString(), s["pack"].toString(), s["favorite"].toBool(), s["animated"].toBool(), s["last_used"].toInteger(),
                    s["keywords"].toVariant().toStringList(), s["networks"].toVariant().toStringList(), s["pack_id"].toString(), s["position"].toInt()});
            took({});
            Q_EMIT changed();
        });
    };
    if (!link_->has(QStringLiteral("packs"))) {
        stickers(std::nullopt, {});
        return;
    }
    // The packs first: a sticker that comes in between is in one that is known.
    link_->request({{"method", "list_sticker_packs"}}, this, [this, stickers](const QJsonObject &reply, const QString &error) {
        if (!error.isEmpty())
            took(error);
        else
            stickers(packsOf(reply), foldersOf(reply));
    });
}

// A round is over, for better or worse.
void Library::took(const QString &error)
{
    if (stale_) {
        pause_.start();
        return;
    }
    reloading_ = false;
    if (!error.isEmpty()) {
        dirty_ = true;
        Q_EMIT toast(explain(error, "Could not load the stickers"));
    }
}

void Library::readSync()
{
    sync({{"method", "sticker_sync_status"}});
}

void Library::sync(const QJsonObject &request)
{
    link_->request(request, this, [this](const QJsonObject &reply, const QString &error) {
        if (!error.isEmpty())
            Q_EMIT toast(explain(error, "Could not change the stickers"));
        setStatus(error.isEmpty() ? reply["status"].toObject() : sync_);
    });
}

void Library::setStatus(const QJsonObject &status)
{
    sync_ = status;
    progress_ = progress_.after(shelf::syncLeft(status));
    Q_EMIT syncChanged();
}

void Library::setSync(bool on)
{
    sync({{"method", "set_sticker_sync"}, {"enabled", on}});
}

void Library::undoSync()
{
    sync({{"method", "undo_sticker_sync"}});
}

int Library::waiting() const
{
    int count = 0;
    if (stock_.packs && native_)
        for (const StickerPack &pack : *stock_.packs)
            for (const PackPresence &on : pack.on)
                count += on.waiting;
    return count;
}

int Library::syncCopies() const
{
    return sync_["running"].toBool() ? 0 : sync_["copied"].toInt();
}

QString Library::syncText() const
{
    return shelf::syncSentence(sync_, accounts_->raw());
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

// Asks for something, and tells only when it cannot be.
void Library::ask(const QJsonObject &request)
{
    link_->request(request, this, [this](const QJsonObject &, const QString &error) {
        if (!error.isEmpty())
            Q_EMIT toast(explain(error, "Could not change the stickers"));
    });
}

void Library::setFavorite(const QString &sticker, bool favorite)
{
    ask({{"method", "set_sticker_favorite"}, {"sticker", sticker}, {"favorite", favorite}});
}

void Library::saveIn(const QString &sticker, const QString &network)
{
    if (!shelf::reachable(stickerAccounts(), network)) {
        Q_EMIT toast(text("No account of that network is connected"));
        return;
    }
    link_->request({{"method", "file_sticker"}, {"sticker", sticker}, {"network", network}, {"favorite", true}}, this,
        [this](const QJsonObject &, const QString &error) { Q_EMIT toast(error.isEmpty() ? text("Sticker saved") : explain(error, "Could not change the stickers")); });
}

void Library::remove(const QString &sticker)
{
    ask({{"method", "remove_sticker"}, {"sticker", sticker}});
}

void Library::setOnNetwork(const QString &key, const QString &network, bool present, bool undoable)
{
    QJsonObject request{{"method", "set_pack_network"}, {"network", network}, {"present", present}};
    if (key.startsWith(QLatin1String("pack:")))
        request["pack"] = key.mid(5);
    else if (key.startsWith(QLatin1String("folder:")))
        request["folder"] = key.mid(7);
    else
        return;
    link_->request(request, this, [=, this](const QJsonObject &reply, const QString &error) {
        if (!error.isEmpty()) {
            Q_EMIT toast(explain(error, "Could not change the stickers"));
            return;
        }
        // It says at once which packs it is at.
        if (stock_.packs) {
            stock_.packs = packsOf(reply);
            stock_.folders = foldersOf(reply);
            Q_EMIT changed();
        }
        if (undoable && !present)
            Q_EMIT tookOff(textWith("Removed from {}", networks::nameFor(network, accounts_->raw())), key, network);
    });
}

void Library::fetchPack(const QString &pack, QObject *context, std::function<void(const QString &failed)> over)
{
    link_->request({{"method", "fetch_pack"}, {"pack", pack}}, context,
        [over = std::move(over)](const QJsonObject &, const QString &error) { over(error.isEmpty() ? QString() : explain(error, "Could not load the stickers")); });
}

bool Library::canRenamePacks() const
{
    return link_->has(QStringLiteral("pack_aliases"));
}

void Library::renamePack(const QString &pack, const QString &name)
{
    if (canRenamePacks())
        ask({{"method", "set_pack_alias"}, {"pack", pack}, {"name", name.trimmed()}});
}

void Library::restorePackName(const QString &pack)
{
    if (canRenamePacks())
        ask({{"method", "set_pack_alias"}, {"pack", pack}, {"name", QJsonValue::Null}});
}

void Library::movePack(const QString &pack, const QString &folder)
{
    ask({{"method", "set_pack_folder"}, {"pack", pack}, {"folder", folder}});
}

void Library::makeFolder(const QString &name, const QString &pack)
{
    QStringList known;
    for (const StickerFolder &folder : std::as_const(stock_.folders))
        known.append(folder.id);
    link_->request({{"method", "edit_sticker_folder"}, {"id", ""}, {"name", name}}, this, [=, this](const QJsonObject &reply, const QString &error) {
        if (!error.isEmpty())
            Q_EMIT toast(explain(error, "Could not create the folder"));
        else if (const QString made = shelf::newAmong(foldersOf(reply), known); !made.isEmpty())
            movePack(pack, made);
    });
}

void Library::renameFolder(const QString &folder, const QString &name)
{
    ask({{"method", "edit_sticker_folder"}, {"id", folder}, {"name", name}});
}

void Library::deleteFolder(const QString &folder)
{
    ask({{"method", "edit_sticker_folder"}, {"id", folder}, {"name", QJsonValue::Null}});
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

bool Library::addTo(const QStringList &stickers, const QString &network)
{
    const QJsonArray accounts = stickerAccounts();
    if (!shelf::reachable(accounts, network)) {
        Q_EMIT toast(textWith("{} is not connected: the stickers were not added", networks::nameFor(network, accounts)));
        return false;
    }
    const QSet<QString> selected(stickers.cbegin(), stickers.cend());
    QStringList missing;
    for (const Sticker &s : all())
        if (selected.contains(s.id) && !s.networks.contains(network))
            missing.append(s.id);
    if (missing.isEmpty()) {
        Q_EMIT toast(text("These stickers are already on this network"));
        return false;
    }
    applyToAll(missing, QStringLiteral("file_sticker"), network);
    return true;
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
                Q_EMIT toast(textCount("{} sticker could not be changed", "{} stickers could not be changed", tally->failed));
            renew();
            readSync();
        });
    }
}
