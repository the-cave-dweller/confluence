// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#pragma once
#include <QJsonObject>
#include <QList>
#include <QObject>
#include <QStringList>
#include <QUrl>

class Accounts;
class Link;

struct Sticker {
    QString id, path, pack;
    bool favorite = false, animated = false;
    qint64 lastUsed = 0;
    QStringList keywords, networks;
    bool operator==(const Sticker &) const = default;
};

// `Library` in QML: the stickers the daemon keeps for every account, and the
// sync that holds the networks alike. Read the first time it is needed.
class Library : public QObject
{
    Q_OBJECT
    Q_PROPERTY(bool syncOn READ syncOn NOTIFY syncChanged)
    Q_PROPERTY(QString syncText READ syncText NOTIFY syncChanged)
    // Copies that can be taken back now; zero while copying.
    Q_PROPERTY(int syncCopies READ syncCopies NOTIFY syncChanged)
    // What turning the sync on would do.
    Q_PROPERTY(QString syncPlan READ syncPlan NOTIFY syncChanged)

public:
    Library(Link *link, Accounts *accounts, QObject *parent = nullptr);

    const QList<Sticker> &all() const { return all_; }
    Accounts *accounts() const { return accounts_; }
    bool syncOn() const { return sync_["enabled"].toBool(); }
    QString syncText() const;
    int syncCopies() const;
    QString syncPlan() const;

    Q_INVOKABLE void ensureLoaded();
    Q_INVOKABLE void readSync();
    Q_INVOKABLE void setSync(bool on);
    Q_INVOKABLE void undoSync();
    Q_INVOKABLE void setFavorite(const QString &sticker, bool favorite);
    // Files it under a network as a favourite.
    Q_INVOKABLE void saveIn(const QString &sticker, const QString &network);
    Q_INVOKABLE void remove(const QString &sticker);
    // Files, packs or folders of pictures.
    Q_INVOKABLE void importFrom(const QList<QUrl> &places);
    Q_INVOKABLE void exportTo(const QStringList &stickers, const QUrl &file);
    // One request per sticker: `file_sticker`, `unfile_sticker` or
    // `remove_sticker`.
    Q_INVOKABLE void applyToAll(const QStringList &stickers, const QString &method, const QString &network = {});

Q_SIGNALS:
    void changed();
    void syncChanged();
    void toast(const QString &text);

private:
    void reload();
    void sync(const QJsonObject &request);
    void importNext(QStringList paths, int total, bool failed);

    Link *link_;
    Accounts *accounts_;
    QList<Sticker> all_;
    QJsonObject sync_;
    bool wanted_ = false, reloading_ = false, stale_ = false;
};
