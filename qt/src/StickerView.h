// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#pragma once
#include "Library.h"
#include "Rows.h"

#include <QSet>
#include <QVariantList>

// The stickers of the library in one scrolled view, by sections: what is
// shown of them, where each thing lies in it, and what is near enough to what is
// in sight to be made. It downloads the packs that come near, and keeps the
// selection of the sticker manager.
class StickerView : public QObject
{
    Q_OBJECT
    // Of the manager: it shows every network of a sticker and the empty folders.
    Q_PROPERTY(bool managing MEMBER managing_ WRITE setManaging NOTIFY refreshed)
    // Whether somebody sees it. While nobody does it stays as it was.
    Q_PROPERTY(bool looked MEMBER looked_ WRITE setLooked NOTIFY refreshed)
    // What is seen of it: its size, how far it is scrolled, the side of a
    // sticker and the height of a heading.
    Q_PROPERTY(qreal width MEMBER width_ WRITE setWidth NOTIFY refreshed)
    Q_PROPERTY(qreal height MEMBER height_ WRITE setHeight NOTIFY refreshed)
    Q_PROPERTY(qreal top READ top WRITE setTop NOTIFY moved)
    Q_PROPERTY(qreal side MEMBER side_ WRITE setSide NOTIFY refreshed)
    Q_PROPERTY(qreal headHeight MEMBER headHeight_ WRITE setHeadHeight NOTIFY refreshed)
    Q_PROPERTY(qreal contentHeight READ contentHeight NOTIFY contentHeightChanged)

    // `all`, `own` (imported, no network holds them) or a protocol.
    Q_PROPERTY(QString source READ source WRITE setSource NOTIFY refreshed)
    // [{id, icon, title}]; empty when there is nothing to tell apart.
    Q_PROPERTY(QVariantList sources READ sources NOTIFY sourcesChanged)
    // {id, icon, title} of the one shown.
    Q_PROPERTY(QVariantMap sourceFace READ sourceFace NOTIFY refreshed)
    // `pack`, `folder` or `all`, and whether there is a choice.
    Q_PROPERTY(QString grouping READ grouping WRITE setGrouping NOTIFY refreshed)
    Q_PROPERTY(bool groupable READ groupable NOTIFY refreshed)
    Q_PROPERTY(QString query MEMBER query_ WRITE setQuery NOTIFY refreshed)

    // The emoji are shown, which are written and are no stickers.
    Q_PROPERTY(bool emoji READ emoji WRITE setEmoji NOTIFY refreshed)
    // What the strip offers, and of that which one is in sight and which one
    // narrows what is shown.
    Q_PROPERTY(Rows *strip READ strip CONSTANT)
    Q_PROPERTY(QString current READ current NOTIFY currentChanged)
    Q_PROPERTY(QString chosen READ chosen NOTIFY currentChanged)

    // What is near: its headings and other lines, and its stickers. And the
    // heading of the section on top, which is not among them.
    Q_PROPERTY(Rows *lines READ lines CONSTANT)
    Q_PROPERTY(Rows *tiles READ tiles CONSTANT)
    Q_PROPERTY(QVariantMap head READ head NOTIFY headChanged)
    Q_PROPERTY(bool empty READ empty NOTIFY refreshed)
    Q_PROPERTY(QString emptyText READ emptyText NOTIFY refreshed)

    // A tap selects rather than shows, and what is selected.
    Q_PROPERTY(bool selecting MEMBER selecting_ WRITE setSelecting NOTIFY pickedChanged)
    Q_PROPERTY(QStringList picked READ picked NOTIFY pickedChanged)

public:
    explicit StickerView(QObject *parent = nullptr);
    static void setLibrary(Library *library) { library_ = library; }

    void setManaging(bool managing);
    void setLooked(bool looked);
    void setWidth(qreal width);
    void setHeight(qreal height);
    qreal top() const { return top_; }
    void setTop(qreal top);
    void setSide(qreal side);
    void setHeadHeight(qreal height);
    qreal contentHeight() const { return contentHeight_; }

    QString source() const { return source_; }
    void setSource(const QString &source);
    QVariantList sources() const { return sources_; }
    QVariantMap sourceFace() const;
    QString grouping() const;
    void setGrouping(const QString &grouping);
    bool groupable() const { return library_ && library_->groupable(); }
    void setQuery(const QString &query);

    bool emoji() const { return emoji_; }
    void setEmoji(bool emoji);
    Rows *strip() const { return strip_; }
    QString current() const;
    QString chosen() const { return filter_.isEmpty() || emoji_ || isSearching() ? QString() : QStringLiteral("only:") + filter_; }

    Rows *lines() const { return lines_; }
    Rows *tiles() const { return tiles_; }
    QVariantMap head() const { return head_; }
    bool empty() const { return sections_.isEmpty(); }
    QString emptyText() const;
    // The sections there are, by their keys.
    Q_INVOKABLE QStringList keys() const;

    // Shows what a thing of the strip is about.
    Q_INVOKABLE void turnTo(const QString &tab);
    // A tap on the mark of a network, in the heading of a section.
    Q_INVOKABLE void tapMark(const QString &section, const QString &network);
    // {acts, pack, folder, link, title, stickers, folders: [{id, title}]} of a
    // section, or of the pack of a part of it.
    Q_INVOKABLE QVariantMap about(const QString &section, int part = -1) const;
    // Downloads again what of a section did not come.
    Q_INVOKABLE void tryAgain(const QString &section);

    bool selecting() const { return selecting_; }
    void setSelecting(bool selecting);
    QStringList picked() const { return QStringList(picked_.cbegin(), picked_.cend()); }
    Q_INVOKABLE void pick(const QString &sticker);
    Q_INVOKABLE void pickAll(const QStringList &stickers);
    // Everything shown, or nothing when all of it is picked already.
    Q_INVOKABLE void pickShown();
    Q_INVOKABLE QStringList shown() const;
    // {path, animated, favorite, about, packName, share, networks: [{id, title, icon}]}: the
    // networks are the ones it can still be saved in. Empty when it is gone.
    Q_INVOKABLE QVariantMap describe(const QString &sticker) const;
    // Networks a selection can be added to, or taken out of.
    Q_INVOKABLE QVariantList targets(bool add) const;

Q_SIGNALS:
    void refreshed();
    void moved();
    void contentHeightChanged();
    void sourcesChanged();
    void currentChanged();
    void headChanged();
    void pickedChanged();
    // It has to be scrolled there.
    void wentTo(qreal top);
    // A pack or a folder is only taken off a network after a yes to this.
    void asks(const QString &question, const QString &section, const QString &network);
    // WhatsApp has to be asked about this pack, or about any that waits.
    void approves(const QString &pack, const QString &section, const QString &network);

private:
    // Where the parts of a section lie.
    struct Band {
        // The line with its title; negative when it has none.
        qreal line;
        qreal top, bottom;
    };
    struct Block {
        qreal top = 0, body = 0, bottom = 0;
        // Where it says what did not come; negative when all did.
        qreal failure = -1;
        QString why;
        QList<Band> bands;
    };

    bool isSearching() const { return !query_.trimmed().isEmpty(); }
    shelf::Look look() const;
    // Reads the library again. `anew` when something else is looked at, which
    // begins at the top; what is in sight stays where it is otherwise.
    void refresh(bool anew);
    void arrange();
    // The place in the layout changed: what is in sight is made again.
    void settle();
    void fill();
    void showHead();
    void bring();
    void scrollTo(qreal top);
    int onTop() const;
    int find(const QString &section) const;
    int columns() const { return qMax(1, int(width_ / side_)); }
    QVariantMap face(int section) const;

    static inline Library *library_ = nullptr;
    Rows *strip_, *lines_, *tiles_;
    QList<shelf::Section> sections_;
    QList<Block> blocks_;
    shelf::Bringing bringing_;
    // Packs whose download the user asked for once more, and marks that said
    // already why they are not possible.
    QSet<QString> again_, told_;
    QString source_ = QStringLiteral("all"), filter_, query_;
    QVariantList sources_;
    QVariantMap head_;
    QString seen_;
    // The section that was gone to, which cannot always reach the top, and how
    // far that was.
    QString aimed_;
    qreal aimedTop_ = 0;
    QSet<QString> picked_;
    qreal width_ = 0, height_ = 0, top_ = 0, side_ = 72, headHeight_ = 44, contentHeight_ = 0, filledTop_ = 0;
    // `chosen_`: the source was; `decided_`: whether these are emoji was.
    bool managing_ = false, looked_ = false, stale_ = true, chosen_ = false, emoji_ = false, decided_ = false, selecting_ = false;
};
