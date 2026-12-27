// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#pragma once
#include <QHash>
#include <QJsonArray>
#include <QJsonObject>
#include <QList>
#include <QSet>
#include <QString>
#include <QStringList>
#include <optional>

struct Sticker {
    QString id, path, pack;
    bool favorite = false, animated = false;
    qint64 lastUsed = 0;
    QStringList keywords = {}, networks = {};
    // The pack it is of, by its id, where packs are known, and its place there.
    QString packId = {};
    int position = 0;
    bool operator==(const Sticker &) const = default;
};

// How a pack is on one network. `state`: `absent`, `native`, `copied`,
// `working`, `excluded` or `refused`.
struct PackPresence {
    QString network, state, reason;
    int count = 0;
    // Packs of WhatsApp it was made into that the user has yet to accept there.
    int waiting = 0;
};

struct StickerPack {
    QString id, title, shortName, origin, folder, kind, icon;
    // How many stickers it has, and how many of them are here.
    int count = 0, have = 0;
    bool archived = false;
    QList<PackPresence> on = {};
    bool hasAlias = false;
};

struct StickerFolder {
    QString id, name;
    int position = 0;
    // One of those that are always the same, and not of the user.
    bool fixed = false;
};

// What of the sticker library is shown, and how it lies: the sections by pack,
// by folder or all together, where each pack is, what the sync says, and which
// packs are brought while they are looked at. Nothing here is on screen.
namespace shelf {

// `pack`, `folder` or `all`, as the settings name them.
enum class Grouping { Pack, Folder, All };
Grouping groupingOf(const QString &name);

// The categories of feeling a sticker can stand for: how many there are, the
// emoji of one and its name.
int moodCount();
QString moodSign(int mood);
QString moodName(int mood);
QString plain(const QString &text);

// A source is `all`, `own` (imported, no network holds them) or a protocol.
bool holds(const QString &source, const Sticker &sticker);
// The one to show among `list`: the one the user picked while it is still
// there, else all of them, which with a single network linked is that one.
// Stickers imported later are then not out of sight behind it.
QString settleSource(const QString &current, bool chosen, const QStringList &list);

// Whether a network has an account that can take a sticker in right now. The
// daemon answers that it will copy and copies afterwards, without a word when
// that fails: a copy that cannot even start is told by the interface.
bool reachable(const QJsonArray &accounts, const QString &network);

// How the library is looked at.
struct Look {
    QString source = QStringLiteral("all");
    Grouping grouping = Grouping::Pack;
    // `favorites`, `mood:N`, or empty for everything.
    QString filter = {};
    // What is looked for; empty for nothing.
    QString query = {};
    QJsonArray accounts = {};
    // The manager includes empty folders and omits the recent section when combined.
    bool managing = false;
};

// A place in a grid: a sticker, or a gap for one that is not here yet, of the
// pack with this id.
struct Tile {
    Sticker sticker;
    QString gapOf;
    bool gap = false;
};

// What lies in a section without anything in between.
struct Part {
    // What stands over it.
    QString title;
    // It is put away on its network.
    bool archived = false;
    // The pack these are of, by its id, when it is only one, and the address it
    // can be had from.
    QString pack, link;
    QList<Tile> tiles;
    bool hasAlias = false;

    QStringList stickers() const;
    // The packs of which something is not here, and where they are among the
    // tiles: from the first to the one after the last.
    struct Lack {
        QString pack;
        int from, to;
    };
    QList<Lack> lacking() const;
};

// How a pack or a folder is on a network, as it is drawn.
struct Mark {
    enum Step {
        // Takes it off, after a yes to what it `says`.
        Ask,
        TakeOff,
        PutOn,
        // `says` why it is not possible; another tap tries again.
        Tell,
        // WhatsApp waits for a yes to the pack that it `says`, or to any.
        Approve,
        Nothing,
    };
    QString network;
    // `full`, it lives there or all of a folder is there; `ring`, a copy;
    // `half`, some of a folder; `dim`; `out`, the user took it out; `busy`;
    // `refused`.
    QString look;
    QString tip;
    Step step = Nothing;
    QString says = {};
};

// What a menu is about.
struct About {
    QString key, link;
    // Where a pack is, or the folder of the user this is. Nothing where packs
    // and folders are not known.
    std::optional<QString> folder;
    // The ids of what is shown of it.
    QStringList stickers;
    bool hasAlias = false;
};

struct Section {
    // `recent`, `favorites`, `loose`, `everything`, `found`, `loading`,
    // `folder:ID`, or `pack:ID`, by its name with a daemon that knows no packs.
    QString key, title;
    // The name of an icon, or else a picture.
    QString icon, picture = {};
    QList<Part> parts = {};
    int count = 0;
    int ready = -1;
    bool archived = false;
    // It goes on where the one before ended, without a heading.
    bool headless = false;
    QList<Mark> marks = {};
    // The folder its pack is in, or a folder of the user itself.
    std::optional<QString> folder = {};

    // Of all of it, or of the pack of one of its parts.
    About about(int part = -1) const;
};

// What the menu of a pack or a folder offers: `move`, `link`, `all`, `rename`
// and `delete`. `selects` where stickers can be selected.
QStringList acts(const About &about, bool selects, bool aliases = false);

// The stickers and their packs, as the daemon told them last.
struct Stock {
    QList<Sticker> stickers;
    // Nothing with a daemon that knows no packs.
    std::optional<QList<StickerPack>> packs = {};
    QList<StickerFolder> folders = {};
    // Whether it told any of this yet.
    bool known = false;

    // Whether all that there is of a pack is here.
    bool isWhole(const QString &pack) const;
    // The folders the user made, in their order.
    QList<StickerFolder> ownFolders() const;
    // Every network that is linked or has stickers.
    QStringList networks(const QJsonArray &accounts) const;
    // Those worth a choice: the networks, the user's own imports when there are
    // any, and all of them before the others when there are several.
    QStringList sources(const QJsonArray &accounts) const;
    // The moods some sticker of a source is of.
    QList<int> moods(const QString &source) const;
    // One after the other.
    QList<Section> sections(const Look &look) const;

private:
    struct Packed {
        StickerPack pack;
        Part part;
    };
    QList<Packed> byPack(const QList<Sticker> &shown, bool withGaps, const QString &source, QList<Sticker> &loose) const;
    QList<Section> byFolder(const Look &look, const QList<Packed> &packs, QList<Section> own) const;
    Section sectionOf(const Packed &packed, const QJsonArray &accounts) const;
    bool canBeMarked(const StickerPack &pack, const QJsonArray &accounts) const;
};

// Something in the strip over the stickers. `id`: `emoji`, the key of a
// section, or `only:` and a filter.
struct Tab {
    QString id, icon, picture, label, title;
};
// `moods` are those some sticker is of, and `favorites` tells whether there are
// any.
QList<Tab> strip(Grouping grouping, const QList<Section> &sections, const QList<int> &moods, bool favorites);

// Where a pack lies that is not all here: from its first line to its last, in
// the content that is scrolled.
struct Place {
    QString pack;
    qreal top, bottom;
};

// What was asked for of the packs that are not here, and how that went.
class Bringing
{
public:
    // The packs to ask for now that this part of the content is in view: each
    // once, when it comes within one screen, the nearest first, and not many at
    // the same time.
    QStringList next(const QList<Place> &places, qreal top, qreal height);
    // The daemon answered: with a sentence when it did not come.
    void over(const QString &pack, const QString &failed);
    // Why one did not come.
    QString failure(const QString &pack) const { return failed_.value(pack); }
    bool hasFailed(const QString &pack) const { return failed_.contains(pack); }
    // Has it asked for once more.
    void again(const QString &pack);
    // Forgets those that are here: they may grow, and are then asked for again.
    void lookAt(const Stock &stock);
    // The connection is another one: what was under way is not, and what
    // failed may do.
    void forget() { *this = {}; }

private:
    QSet<QString> asked_, underWay_;
    QHash<QString, QString> failed_;
};

// What the sync does, or what is missing, from its status.
QString syncSentence(const QJsonObject &status, const QJsonArray &accounts);
// How many it still has to copy or to remove; zero while it does nothing.
int syncLeft(const QJsonObject &status);

// How far something is of which only what is left is known.
struct Progress {
    // The most that was left since it began.
    int of = 0, left = 0;

    Progress after(int now) const { return {now == 0 ? 0 : qMax(of, now), now}; }
    // Negative while there is nothing to do.
    qreal fraction() const { return left > 0 ? qreal(of - left) / of : -1; }
    bool operator==(const Progress &) const = default;
};

// The folder that was just made: the last one that was not `known`.
QString newAmong(const QList<StickerFolder> &folders, const QStringList &known);

} // namespace shelf
