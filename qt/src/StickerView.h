// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#pragma once
#include "Library.h"

#include <QAbstractListModel>
#include <QSet>
#include <QVariantList>

// The part of the library a panel shows: by the network each sticker comes
// from, then by category or pack, or searched. It also keeps the selection of
// the sticker manager.
class StickerView : public QAbstractListModel
{
    Q_OBJECT
    // `all`, `own` (imported, no network holds them) or a protocol. One that
    // was never set is only where the panel opened, and gives way when there
    // are others to tell apart.
    Q_PROPERTY(QString source READ source WRITE setSource NOTIFY refreshed)
    // [{id, icon, title}]; empty when there is nothing to tell apart.
    Q_PROPERTY(QVariantList sources READ sources NOTIFY refreshed)
    // `recent`, `favorites`, `everything`, `mood:N`, `pack:NAME`, or `emoji`,
    // which are written and are no stickers.
    Q_PROPERTY(QString tab READ tab WRITE setTab NOTIFY refreshed)
    // [{id, icon, label, title}]
    Q_PROPERTY(QVariantList tabs READ tabs NOTIFY refreshed)
    Q_PROPERTY(QStringList packs READ packs NOTIFY refreshed)
    Q_PROPERTY(QString query MEMBER query_ WRITE setQuery NOTIFY refreshed)
    Q_PROPERTY(QString emptyText READ emptyText NOTIFY refreshed)
    // The manager opens on everything, always offers `all`, and marks stickers.
    Q_PROPERTY(bool managing MEMBER managing_ WRITE setManaging NOTIFY refreshed)
    Q_PROPERTY(QStringList picked READ picked NOTIFY pickedChanged)
    Q_PROPERTY(int count READ count NOTIFY refreshed)

public:
    enum Role { IdRole = Qt::UserRole + 1, PathRole, AnimatedRole, FavoriteRole, IconsRole, PickedRole };

    explicit StickerView(QObject *parent = nullptr);
    static void setLibrary(Library *library) { library_ = library; }

    int rowCount(const QModelIndex &parent = {}) const override;
    QVariant data(const QModelIndex &index, int role) const override;
    QHash<int, QByteArray> roleNames() const override;

    int count() const { return int(shown_.size()); }
    QString source() const { return source_; }
    void setSource(const QString &source);
    QVariantList sources() const { return sources_; }
    QString tab() const { return tab_; }
    void setTab(const QString &tab);
    QVariantList tabs() const { return tabs_; }
    QStringList packs() const { return packs_; }
    void setQuery(const QString &query);
    void setManaging(bool managing);
    QString emptyText() const;
    QStringList picked() const { return QStringList(picked_.cbegin(), picked_.cend()); }

    Q_INVOKABLE void pick(const QString &sticker);
    // Everything shown, or nothing when all of it is picked already.
    Q_INVOKABLE void pickShown();
    Q_INVOKABLE void unpick();
    Q_INVOKABLE QStringList shown() const;
    // {path, animated, favorite, about, networks: [{id, title, icon}]}: the
    // networks are the ones it can still be saved in.
    Q_INVOKABLE QVariantMap describe(const QString &sticker) const;
    // Networks a selection can be added to, or taken out of.
    Q_INVOKABLE QVariantList targets(bool add) const;

Q_SIGNALS:
    void refreshed();
    void pickedChanged();

private:
    void refresh();
    QList<Sticker> inSource() const;
    bool matches(const Sticker &sticker, const QString &query) const;
    QStringList networks() const;

    static inline Library *library_ = nullptr;
    QList<Sticker> shown_;
    QString source_, tab_, query_;
    QVariantList sources_, tabs_;
    QStringList packs_;
    QSet<QString> picked_;
    // `decided_`: the tab was chosen, by the user or for what there is.
    bool managing_ = false, chosen_ = false, decided_ = false;
};
