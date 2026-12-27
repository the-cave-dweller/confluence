// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#pragma once
#include "Shelf.h"

#include <QJsonObject>
#include <QList>
#include <QObject>
#include <QSet>
#include <QTimer>
#include <QStringList>
#include <QUrl>
#include <QVariantList>
#include <functional>

class Accounts;
class Link;
class Settings;

// `Library` in QML: the stickers and packs the daemon keeps for every account,
// and the sync that holds the networks alike. Read the first time it is needed.
class Library : public QObject
{
    Q_OBJECT
    Q_PROPERTY(bool syncOn READ syncOn NOTIFY syncChanged)
    Q_PROPERTY(QString syncText READ syncText NOTIFY syncChanged)
    // How far it is with what it copies or removes, from 0 to 1; negative while
    // that is nothing.
    Q_PROPERTY(qreal syncDone READ syncDone NOTIFY syncChanged)
    // Copies that can be taken back now; zero while it works. Also while others
    // wait to be removed: that may take days for a network that is away.
    Q_PROPERTY(int syncCopies READ syncCopies NOTIFY syncChanged)
    // What turning the sync on would do.
    Q_PROPERTY(QString syncPlan READ syncPlan NOTIFY syncChanged)
    // [{id, path, animated}], the first favourites: to begin a conversation
    // with one tap.
    Q_PROPERTY(QVariantList greetings READ greetings NOTIFY changed)
    // Packs that wait for the user to accept them in WhatsApp.
    Q_PROPERTY(int waiting READ waiting NOTIFY changed)

public:
    Library(Link *link, Accounts *accounts, Settings *settings, QObject *parent = nullptr);

    const shelf::Stock &stock() const { return stock_; }
    const QList<Sticker> &all() const { return stock_.stickers; }
    Accounts *accounts() const { return accounts_; }
    // How the stickers are grouped, as the settings say, and whether that can
    // be chosen: only with a daemon that knows packs and keeps settings.
    QString grouping() const { return grouping_; }
    bool groupable() const { return groupable_; }
    void setGrouping(const QString &grouping);
    bool canRenamePacks() const;
    QJsonArray stickerAccounts() const;
    Q_INVOKABLE void renamePack(const QString &pack, const QString &name);
    Q_INVOKABLE void restorePackName(const QString &pack);
    bool syncOn() const { return sync_["enabled"].toBool(); }
    QString syncText() const;
    qreal syncDone() const { return progress_.fraction(); }
    int syncCopies() const;
    int waiting() const;
    QString syncPlan() const;
    QVariantList greetings() const;

    // Whether something that shows stickers is on screen. What changes while
    // nothing does is read when they are looked at again.
    Q_INVOKABLE void look(QObject *who, bool looks);
    Q_INVOKABLE void readSync();
    Q_INVOKABLE void setSync(bool on);
    Q_INVOKABLE void undoSync();
    Q_INVOKABLE void setFavorite(const QString &sticker, bool favorite);
    // Files it under a network as a favourite, with a word to the user when it
    // is there and when it cannot be.
    Q_INVOKABLE void saveIn(const QString &sticker, const QString &network);
    Q_INVOKABLE void remove(const QString &sticker);

    // Puts a pack or a folder, by the key of its section, on a network or takes
    // it off. The user is offered a way back of what they were not asked about,
    // `undoable`.
    Q_INVOKABLE void setOnNetwork(const QString &key, const QString &network, bool present, bool undoable = false);
    // Downloads what is not here of a pack. `over` gets a sentence when that
    // fails, and an empty one when it is here.
    void fetchPack(const QString &pack, QObject *context, std::function<void(const QString &failed)> over);
    // An empty folder: the one it was in at first.
    Q_INVOKABLE void movePack(const QString &pack, const QString &folder);
    // Makes a folder with that name and puts a pack in it.
    Q_INVOKABLE void makeFolder(const QString &name, const QString &pack);
    Q_INVOKABLE void renameFolder(const QString &folder, const QString &name);
    Q_INVOKABLE void deleteFolder(const QString &folder);

    // Files, packs or folders of pictures.
    Q_INVOKABLE void importFrom(const QList<QUrl> &places);
    Q_INVOKABLE void exportTo(const QStringList &stickers, const QUrl &file);
    // One request per sticker: `unfile_sticker` or `remove_sticker`.
    Q_INVOKABLE void applyToAll(const QStringList &stickers, const QString &method, const QString &network = {});
    // Adds them to a network, except the ones it already holds: those are the
    // user's own there, and asking again would make them copies of the sync,
    // which `undoSync` takes off the network. False, with a word to the user,
    // when no account of the network is connected.
    Q_INVOKABLE bool addTo(const QStringList &stickers, const QString &network);

Q_SIGNALS:
    void changed();
    void syncChanged();
    void groupingChanged();
    // The daemon is there again: what was asked of it before is lost.
    void cameBack();
    void toast(const QString &text);
    // Something is no longer on a network, and `setOnNetwork` puts it back.
    void tookOff(const QString &text, const QString &key, const QString &network);

private:
    // Has the library read again, now or once somebody looks at it.
    void renew();
    void reload();
    void took(const QString &error);
    void ask(const QJsonObject &request);
    void sync(const QJsonObject &request);
    void setStatus(const QJsonObject &status);
    void follow();
    void importNext(QStringList paths, int total, bool failed);

    Link *link_;
    Accounts *accounts_;
    Settings *settings_;
    shelf::Stock stock_;
    QJsonObject sync_;
    shelf::Progress progress_;
    QString grouping_ = QStringLiteral("pack");
    bool groupable_ = false;
    bool direct_ = true;
    // It is the one in ARTON.
    bool native_ = false;
    QSet<QObject *> lookers_;
    // It was asked for once; it changed since; it is being read; it changed
    // while it was.
    bool wanted_ = false, dirty_ = false, reloading_ = false, stale_ = false;
    QTimer pause_;
};
