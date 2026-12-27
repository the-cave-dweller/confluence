// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#include "Shelf.h"

#include "Networks.h"
#include "Texts.h"

#include <algorithm>

namespace shelf {

namespace {

// Recently used stickers shown in their section.
constexpr int RECENT_LIMIT = 40;
// Grey places shown until the library is there.
constexpr int UNTIL_KNOWN = 12;
// Packs brought at the same time.
constexpr int AT_ONCE = 2;

// Emotion categories, told by the emojis a sticker stands for: the emoji of
// the tab, its name and the emojis that belong to it. As in the GTK panel.
struct Mood {
    const char *emoji, *name, *members;
};
constexpr Mood MOODS[] = {
    {"❤️", QT_TR_NOOP("Love"), "❤😍🥰😘💕💖💗💓💞💘💝😻🫶💋♥🩷💜💙💚🧡💛🤍🖤💑💏"},
    {"😂", QT_TR_NOOP("Happy"), "😀😃😄😁😆😂🤣😊🙂😉😎🤩😋😛😜🤪😺😸😹🙃☺😇🤭😅"},
    {"😢", QT_TR_NOOP("Sad"), "😢😭😞😔😟🙁☹😿🥺😥😓😩😫💔😪🥲"},
    {"😠", QT_TR_NOOP("Angry"), "😠😡🤬😤👿💢😾🙄😒🖕"},
    {"🎉", QT_TR_NOOP("Celebration"), "🎉🥳🎊🎂🎈🍾🥂🎁🏆👏🙌💃🕺✨🎆🎇"},
    {"👋", QT_TR_NOOP("Greetings"), "👋🤗🙏🤝👍🫡✌🤙💪😴🌙☀🌅🫂"},
};

// The folders that are always the same, in their order.
struct Fixed {
    const char *id, *name, *icon;
};
constexpr Fixed FIXED[] = {
    {"favourites", QT_TR_NOOP("Favourites"), "star"},
    {"recent", QT_TR_NOOP("Recent"), "clock"},
    {"installed", QT_TR_NOOP("Installed"), "confluence-sticker-symbolic"},
    {"mine", QT_TR_NOOP("My packs"), "person"},
    // The same word in both languages.
    {"premium", "Premium", "premium"},
    {"archived", QT_TR_NOOP("Archived"), "package"},
    {"emoji", QT_TR_NOOP("Emoji"), "emoji"},
    {"masks", QT_TR_NOOP("Masks"), "mask"},
    {"imported", QT_TR_NOOP("Imported"), "import"},
    {"loose", QT_TR_NOOP("Loose stickers"), "pictures"},
};

// Emojis compare without the variation selector and skin tone they may carry,
// which networks add or leave out freely.
QList<uint> plainPoints(const QString &text)
{
    QList<uint> out;
    const QList<uint> points = text.toUcs4();
    for (uint c : points)
        if (c != 0xfe0f && !(c >= 0x1f3fb && c <= 0x1f3ff))
            out.append(c);
    return out;
}

bool inMood(const Sticker &sticker, int mood)
{
    static const QList<QList<uint>> members = [] {
        QList<QList<uint>> out;
        for (const Mood &m : MOODS)
            out.append(QString::fromUtf8(m.members).toUcs4());
        return out;
    }();
    if (mood < 0 || mood >= members.size())
        return false;
    for (const QString &word : sticker.keywords) {
        const QList<uint> points = plainPoints(word);
        if (std::any_of(points.begin(), points.end(), [&](uint c) { return members[mood].contains(c); }))
            return true;
    }
    return false;
}

// Whether a sticker is found by what was written, without what `plain` leaves
// out.
bool matches(const Sticker &sticker, const QString &query, const QJsonArray &accounts)
{
    if (sticker.pack.contains(query, Qt::CaseInsensitive))
        return true;
    for (const QString &word : sticker.keywords)
        if (plain(word).contains(query, Qt::CaseInsensitive))
            return true;
    // A category's name finds the stickers of that category.
    for (int i = 0; i < int(std::size(MOODS)); ++i) {
        const QString name = QString::fromUtf8(MOODS[i].name);
        if ((name.startsWith(query, Qt::CaseInsensitive) || text(name).startsWith(query, Qt::CaseInsensitive)) && inMood(sticker, i))
            return true;
    }
    return std::any_of(sticker.networks.begin(), sticker.networks.end(), [&](const QString &network) { return networks::nameFor(network, accounts).startsWith(query, Qt::CaseInsensitive); });
}

bool passes(const QString &filter, const Sticker &sticker)
{
    return filter.isEmpty() || (filter == QLatin1String("favorites") ? sticker.favorite : inMood(sticker, filter.mid(5).toInt()));
}

bool isThere(const QString &state)
{
    return state == QLatin1String("native") || state == QLatin1String("copied");
}

// Whether what a pack still lacks belongs to a source.
bool hasPack(const QString &source, const StickerPack &pack)
{
    const auto isOn = [](const PackPresence &on) { return isThere(on.state) || on.state == QLatin1String("working"); };
    if (source == QLatin1String("all"))
        return true;
    if (source == QLatin1String("own"))
        return std::none_of(pack.on.begin(), pack.on.end(), isOn);
    return std::any_of(pack.on.begin(), pack.on.end(), [&](const PackPresence &on) { return on.network == source && isOn(on); });
}

// The mark of a pack for a network. `name` is that of the network.
Mark markOf(const StickerPack &pack, const PackPresence &on, const QString &name)
{
    const auto of = [&](const QString &sentence) { return textWith2(sentence, pack.title, name); };
    const QString reason = on.reason.isEmpty() ? QString() : daemonText(on.reason);
    Mark mark{on.network, QStringLiteral("dim"), {}, Mark::PutOn};
    if (on.state == QLatin1String("native"))
        mark = {on.network, QStringLiteral("full"), of(QT_TR_NOOP("{} on {}: installed")), Mark::Ask, textWith("Remove this pack from your {} account?", name)};
    else if (on.state == QLatin1String("copied"))
        mark = {on.network, QStringLiteral("ring"), of(QT_TR_NOOP("{} on {}: copy")), Mark::TakeOff};
    else if (on.state == QLatin1String("excluded"))
        mark = {on.network, QStringLiteral("out"), of(QT_TR_NOOP("{} on {}: taken out")), Mark::PutOn};
    else if (on.state == QLatin1String("working"))
        mark = {on.network, QStringLiteral("busy"), of(QT_TR_NOOP("{} on {}: copying…")), Mark::Nothing};
    else if (on.state == QLatin1String("refused"))
        mark = {on.network, QStringLiteral("refused"), of(QT_TR_NOOP("{} on {}: not possible")), Mark::Tell};
    else
        mark.tip = of(QT_TR_NOOP("{} on {}: not there"));
    if (on.waiting > 0)
        mark = {on.network, QStringLiteral("half"), of(isThere(on.state) ? QT_TR_NOOP("{} on {}: a part of it") : QT_TR_NOOP("{} on {}: waits for your approval")), Mark::Approve, pack.id};
    if (mark.step == Mark::Tell)
        mark.says = reason.isEmpty() ? mark.tip : reason;
    if (isThere(on.state) && on.count < pack.count)
        mark.tip += QLatin1Char('\n') + textWith2("{} of {} stickers", QString::number(on.count), QString::number(pack.count));
    if (!reason.isEmpty())
        mark.tip += QLatin1Char('\n') + reason;
    return mark;
}

// The mark of a folder for a network, over the packs in it that can be there.
Mark markOf(const QString &title, const QList<StickerPack> &packs, const QString &network, const QString &name)
{
    QStringList states;
    bool waits = false, isAsked = true;
    for (const StickerPack &pack : packs)
        for (const PackPresence &on : pack.on)
            if (on.network == network) {
                states.append(on.state);
                waits = waits || on.waiting > 0;
                isAsked = isAsked && (on.waiting > 0 || isThere(on.state));
                break;
            }
    const qsizetype there = std::count_if(states.begin(), states.end(), isThere);
    const auto of = [&](const QString &sentence) { return textWith2(sentence, title, name); };
    if (states.contains(QLatin1String("working")))
        return {network, QStringLiteral("busy"), of(QT_TR_NOOP("{} on {}: copying…")), Mark::Nothing};
    if (waits && isAsked)
        return {network, QStringLiteral("half"), of(QT_TR_NOOP("{} on {}: waits for your approval")), Mark::Approve};
    if (there == 0)
        return {network, QStringLiteral("dim"), of(QT_TR_NOOP("{} on {}: not there")), Mark::PutOn};
    if (there < states.size())
        return {network, QStringLiteral("half"), of(QT_TR_NOOP("{} on {}: a part of it")), Mark::PutOn};
    if (!states.contains(QLatin1String("native")))
        return {network, QStringLiteral("full"), of(QT_TR_NOOP("{} on {}: copy")), Mark::TakeOff};
    return {network, QStringLiteral("full"), of(QT_TR_NOOP("{} on {}: installed")), Mark::Ask,
        there == 1 ? textWith("Remove this pack from your {} account?", name) : textWith2("Remove {} packs from your {} account?", QString::number(there), name)};
}

// The address of a pack, when it has one others can open.
QString linkOf(const StickerPack &pack)
{
    if (pack.shortName.startsWith(QLatin1String("https://")))
        return pack.shortName;
    if (pack.shortName.isEmpty() || pack.origin != QLatin1String("telegram"))
        return {};
    return QStringLiteral("https://t.me/%1/%2").arg(pack.kind == QLatin1String("emoji") ? QStringLiteral("addemoji") : QStringLiteral("addstickers"), pack.shortName);
}

QList<Tile> tilesOf(const QList<Sticker> &stickers)
{
    QList<Tile> tiles;
    tiles.reserve(stickers.size());
    for (const Sticker &sticker : stickers)
        tiles.append({sticker, {}, false});
    return tiles;
}

Section sectionWith(const QString &key, const QString &title, const char *icon, const QList<Part> &parts)
{
    Section section{key, title, QString::fromLatin1(icon)};
    section.parts = parts;
    for (const Part &part : parts)
        section.count += int(part.tiles.size());
    return section;
}

int missing(const QJsonObject &status)
{
    int count = 0;
    const QJsonArray pending = status["pending"].toArray();
    for (const QJsonValue &lack : pending)
        count += lack["count"].toInt();
    return count;
}

// How many copies are being made, by the sync or because the user asked for
// them.
int copiesLeft(const QJsonObject &status)
{
    const int asked = status["asked"].toInt();
    return status["enabled"].toBool() && status["running"].toBool() ? qMax(missing(status), asked) : asked;
}

// Whether all the copies are being taken back, which turns the sync off: the
// ones still in place are the ones left to remove.
bool isRemoving(const QJsonObject &status)
{
    return status["removing"].toBool() && status["running"].toBool() && !status["enabled"].toBool() && status["copied"].toInt() > 0;
}

} // namespace

Grouping groupingOf(const QString &name)
{
    return name == QLatin1String("folder") ? Grouping::Folder : name == QLatin1String("all") ? Grouping::All : Grouping::Pack;
}

int moodCount()
{
    return int(std::size(MOODS));
}

QString moodSign(int mood)
{
    return QString::fromUtf8(MOODS[mood].emoji);
}

QString moodName(int mood)
{
    return text(QString::fromUtf8(MOODS[mood].name));
}

QString plain(const QString &text)
{
    const QList<uint> points = plainPoints(text);
    return QString::fromUcs4(reinterpret_cast<const char32_t *>(points.constData()), points.size());
}

bool holds(const QString &source, const Sticker &sticker)
{
    return source == QLatin1String("all") || (source == QLatin1String("own") ? sticker.networks.isEmpty() : sticker.networks.contains(source));
}

QString settleSource(const QString &current, bool chosen, const QStringList &list)
{
    return chosen && list.contains(current) ? current : QStringLiteral("all");
}

bool reachable(const QJsonArray &accounts, const QString &network)
{
    return std::any_of(accounts.begin(), accounts.end(), [&](const QJsonValue &a) {
        return a["protocol"].toString() == network && a["state"]["state"].toString() == QLatin1String("online");
    });
}

QStringList Part::stickers() const
{
    QStringList ids;
    for (const Tile &tile : tiles)
        if (!tile.gap)
            ids.append(tile.sticker.id);
    return ids;
}

QList<Part::Lack> Part::lacking() const
{
    QList<Lack> found;
    for (int at = 0; at < tiles.size(); ++at) {
        const Tile &tile = tiles[at];
        if (!tile.gap || tile.gapOf.isEmpty())
            continue;
        // All of it is of that pack, also what is here.
        if (!pack.isEmpty())
            return {{tile.gapOf, 0, int(tiles.size())}};
        if (!found.isEmpty() && found.last().pack == tile.gapOf)
            found.last().to = at + 1;
        else
            found.append({tile.gapOf, at, at + 1});
    }
    return found;
}

About Section::about(int part) const
{
    if (part >= 0 && part < parts.size()) {
        const Part &one = parts[part];
        const bool packed = !one.pack.isEmpty();
        return {packed ? QStringLiteral("pack:") + one.pack : key, one.link, folder ? folder : packed ? std::optional(QString()) : std::nullopt, one.stickers(), one.hasAlias};
    }
    QStringList stickers;
    for (const Part &one : parts)
        stickers += one.stickers();
    return {key, key.startsWith(QLatin1String("pack:")) && !parts.isEmpty() ? parts.first().link : QString(), folder, stickers, !parts.isEmpty() && parts.first().hasAlias};
}

QStringList acts(const About &about, bool selects, bool aliases)
{
    if (about.key.startsWith(QLatin1String("folder:")) && about.folder)
        return {QStringLiteral("rename"), QStringLiteral("delete")};
    QStringList offered;
    if (!about.key.startsWith(QLatin1String("pack:")))
        return offered;
    if (about.folder)
        offered.append(QStringLiteral("move"));
    if (!about.link.isEmpty())
        offered.append(QStringLiteral("link"));
    if (selects && !about.stickers.isEmpty())
        offered.append(QStringLiteral("all"));
    if (aliases && about.folder) {
        offered.append(QStringLiteral("rename-pack"));
        if (about.hasAlias)
            offered.append(QStringLiteral("restore-pack"));
    }
    return offered;
}

bool Stock::isWhole(const QString &pack) const
{
    return packs && std::any_of(packs->begin(), packs->end(), [&](const StickerPack &one) { return one.id == pack && one.have >= one.count; });
}

QList<StickerFolder> Stock::ownFolders() const
{
    QList<StickerFolder> own;
    std::copy_if(folders.begin(), folders.end(), std::back_inserter(own), [](const StickerFolder &folder) { return !folder.fixed; });
    std::stable_sort(own.begin(), own.end(), [](const StickerFolder &a, const StickerFolder &b) { return a.position < b.position; });
    return own;
}

QStringList Stock::networks(const QJsonArray &accounts) const
{
    QStringList out = networks::linked(accounts);
    for (const Sticker &sticker : stickers)
        for (const QString &network : sticker.networks)
            if (!out.contains(network))
                out.append(network);
    return out;
}

QStringList Stock::sources(const QJsonArray &accounts) const
{
    QStringList list = networks(accounts);
    if (std::any_of(stickers.begin(), stickers.end(), [](const Sticker &sticker) { return sticker.networks.isEmpty(); }))
        list.append(QStringLiteral("own"));
    // With a single one there is nothing to tell apart.
    if (list.size() > 1)
        list.prepend(QStringLiteral("all"));
    return list;
}

QList<int> Stock::moods(const QString &source) const
{
    QList<int> out;
    for (int mood = 0; mood < moodCount(); ++mood)
        if (std::any_of(stickers.begin(), stickers.end(), [&](const Sticker &sticker) { return holds(source, sticker) && inMood(sticker, mood); }))
            out.append(mood);
    return out;
}

// The packs and what is shown of each, in their order, and in `loose` the
// stickers that are in none.
QList<Stock::Packed> Stock::byPack(const QList<Sticker> &shown, bool withGaps, const QString &source, QList<Sticker> &loose) const
{
    QHash<QString, QList<Sticker>> of;
    QList<Packed> out;
    if (packs) {
        QSet<QString> there;
        for (const StickerPack &pack : *packs)
            there.insert(pack.id);
        for (const Sticker &sticker : shown)
            (there.contains(sticker.packId) ? of[sticker.packId] : loose).append(sticker);
        for (const StickerPack &pack : *packs) {
            QList<Sticker> own = of.take(pack.id);
            std::stable_sort(own.begin(), own.end(), [](const Sticker &a, const Sticker &b) { return a.position < b.position; });
            Part part{{}, pack.archived, pack.id, linkOf(pack), tilesOf(own), pack.hasAlias};
            if (withGaps && hasPack(source, pack))
                for (int i = pack.have; i < pack.count; ++i)
                    part.tiles.append({{}, pack.id, true});
            if (!part.tiles.isEmpty())
                out.append({pack, part});
        }
        return out;
    }
    // Only their names are known.
    for (const Sticker &sticker : shown)
        (sticker.pack.isEmpty() ? loose : of[sticker.pack]).append(sticker);
    for (auto one = of.cbegin(); one != of.cend(); ++one) {
        StickerPack pack;
        pack.id = pack.title = one.key();
        out.append({pack, {{}, false, {}, {}, tilesOf(one.value())}});
    }
    std::sort(out.begin(), out.end(), [](const Packed &a, const Packed &b) {
        const int order = QString::compare(a.pack.title, b.pack.title, Qt::CaseInsensitive);
        return order != 0 ? order < 0 : a.pack.title < b.pack.title;
    });
    return out;
}

// Whether there is anything to choose between: another network, and a pack that
// may be on it.
bool Stock::canBeMarked(const StickerPack &pack, const QJsonArray &accounts) const
{
    // The one in ARTON never has a pack by itself.
    return packs && pack.kind == QLatin1String("stickers") && (networks::linked(accounts).size() > 1 || networks::hasNative(accounts));
}

// The section of a pack that is one by itself.
Section Stock::sectionOf(const Packed &packed, const QJsonArray &accounts) const
{
    const StickerPack &pack = packed.pack;
    Section section = sectionWith(QStringLiteral("pack:") + pack.id, pack.title, "confluence-sticker-symbolic", {packed.part});
    section.picture = pack.icon;
    for (const Tile &tile : packed.part.tiles) {
        if (!section.picture.isEmpty() || tile.gap)
            break;
        section.picture = tile.sticker.path;
    }
    if (canBeMarked(pack, accounts)) {
        const QStringList linked = networks::linked(accounts);
        for (const PackPresence &on : pack.on)
            if (linked.contains(on.network))
                section.marks.append(markOf(pack, on, networks::nameFor(on.network, accounts)));
    }
    section.archived = pack.archived;
    if (packs)
        section.folder = pack.folder;
    return section;
}

QList<Section> Stock::sections(const Look &look) const
{
    if (!known) {
        Part part;
        part.tiles.fill({{}, {}, true}, UNTIL_KNOWN);
        Section waits = sectionWith(QStringLiteral("loading"), text("Stickers"), "confluence-sticker-symbolic", {part});
        waits.count = 0;
        waits.headless = true;
        return {waits};
    }
    if (const QString query = plain(look.query.trimmed()); !query.isEmpty()) {
        QList<Sticker> found;
        std::copy_if(stickers.begin(), stickers.end(), std::back_inserter(found), [&](const Sticker &sticker) { return holds(look.source, sticker) && matches(sticker, query, look.accounts); });
        if (found.isEmpty())
            return {};
        Section section = sectionWith(QStringLiteral("found"), text("Stickers"), "search", {{{}, false, {}, {}, tilesOf(found)}});
        section.headless = true;
        return {section};
    }
    QList<Sticker> shown, used, liked, loose;
    for (const Sticker &sticker : stickers) {
        if (!holds(look.source, sticker) || !passes(look.filter, sticker))
            continue;
        shown.append(sticker);
        // The daemon lists the most recently used first.
        if (sticker.lastUsed > 0 && used.size() < RECENT_LIMIT)
            used.append(sticker);
        if (sticker.favorite)
            liked.append(sticker);
    }
    const QList<Packed> packed = byPack(shown, look.filter.isEmpty(), look.source, loose);
    const auto only = [](const char *key, const QString &title, const char *icon, const QList<Sticker> &some) { return sectionWith(QString::fromLatin1(key), title, icon, {{{}, false, {}, {}, tilesOf(some)}}); };
    const Section recent = only("recent", text("Recent"), "clock", used);
    const Section favorites = only("favorites", text("Favourites"), "star", liked);
    const Section rest = only("loose", text("Loose stickers"), "pictures", loose);
    QList<Section> out;
    // There is nothing else to go by where only the names are known.
    switch (packs ? look.grouping : Grouping::Pack) {
    case Grouping::Pack:
        out = {recent, favorites};
        for (const Packed &one : packed)
            out.append(sectionOf(one, look.accounts));
        out.append(rest);
        break;
    case Grouping::Folder:
        return byFolder(look, packed, {favorites, recent, rest});
    case Grouping::All: {
        Part all;
        for (const Packed &one : packed)
            all.tiles += one.part.tiles;
        all.tiles += rest.parts.first().tiles;
        Section everything = sectionWith(QStringLiteral("everything"), text("All stickers"), "grid", {all});
        everything.ready = int(shown.size());
        everything.headless = !look.managing;
        if (!look.managing)
            out.append(recent);
        out.append(everything);
        break;
    }
    }
    out.removeIf([](const Section &section) { return section.count == 0; });
    return out;
}

// `own` are the sections that are no folder of the daemon.
QList<Section> Stock::byFolder(const Look &look, const QList<Packed> &packed, QList<Section> own) const
{
    struct One {
        QString id, title;
        const char *icon;
        bool isOwn;
    };
    QList<One> all;
    for (const Fixed &fixed : FIXED)
        all.append({QString::fromLatin1(fixed.id), text(QString::fromUtf8(fixed.name)), fixed.icon, false});
    const QList<StickerFolder> made = ownFolders();
    for (const StickerFolder &folder : made)
        all.append({folder.id, folder.name, "folder", true});
    QSet<QString> told;
    for (const One &one : std::as_const(all))
        told.insert(one.id);
    const QHash<QString, QString> keys{{"favourites", "favorites"}, {"recent", "recent"}, {"loose", "loose"}};
    QList<Section> out;
    for (const One &one : std::as_const(all)) {
        const QString key = keys.value(one.id);
        const bool isLoose = key == QLatin1String("loose");
        // The stickers without a pack before the packs: under the title of one
        // they would pass for its own.
        QList<Part> parts;
        for (const Section &section : std::as_const(own))
            if (section.key == key && section.count > 0)
                parts = section.parts;
        if (!key.isEmpty() && !isLoose) {
            if (!parts.isEmpty())
                out.append(sectionWith(key, one.title, one.icon, parts));
            continue;
        }
        for (const Packed &each : packed) {
            // One in a folder that nobody tells of is not lost.
            if (each.pack.folder != one.id && !(isLoose && !told.contains(each.pack.folder)))
                continue;
            parts.append(each.part);
            parts.last().title = each.pack.title;
        }
        if (isLoose) {
            // It is no folder that could be on a network as one.
            if (!parts.isEmpty())
                out.append(sectionWith(key, one.title, one.icon, parts));
            continue;
        }
        QList<StickerPack> marked;
        bool holdsSome = false;
        for (const StickerPack &pack : *packs) {
            if (pack.folder != one.id)
                continue;
            holdsSome = true;
            if (canBeMarked(pack, look.accounts))
                marked.append(pack);
        }
        // One of the user that holds nothing at all can still be renamed and
        // deleted.
        const bool stays = one.isOwn && look.managing && look.filter.isEmpty() && look.source == QLatin1String("all") && !holdsSome;
        if (parts.isEmpty() && !stays)
            continue;
        Section section = sectionWith(QStringLiteral("folder:") + one.id, one.title, one.icon, parts);
        if (!marked.isEmpty()) {
            const QStringList linked = networks::linked(look.accounts);
            for (const QString &network : linked)
                section.marks.append(markOf(one.title, marked, network, networks::nameFor(network, look.accounts)));
        }
        if (one.isOwn)
            section.folder = one.id;
        out.append(section);
    }
    return out;
}

QList<Tab> strip(Grouping grouping, const QList<Section> &sections, const QList<int> &moods, bool favorites)
{
    QList<Tab> tabs{{QStringLiteral("emoji"), QStringLiteral("emoji"), {}, {}, text("Emoji")}};
    const auto to = [&tabs](const Section &section) { tabs.append({section.key, section.icon, section.picture, {}, section.title}); };
    const auto isFirst = [](const Section &section) { return section.key == QLatin1String("recent") || section.key == QLatin1String("favorites"); };
    if (grouping == Grouping::Folder) {
        for (const Section &section : sections)
            to(section);
        return tabs;
    }
    for (const Section &section : sections)
        if (isFirst(section))
            to(section);
    if (grouping == Grouping::All && favorites)
        tabs.append({QStringLiteral("only:favorites"), QStringLiteral("star"), {}, {}, text("Favourites")});
    for (const int mood : moods)
        tabs.append({QStringLiteral("only:mood:%1").arg(mood), {}, {}, moodSign(mood), moodName(mood)});
    if (grouping == Grouping::Pack)
        for (const Section &section : sections)
            if (!isFirst(section))
                to(section);
    return tabs;
}

QStringList Bringing::next(const QList<Place> &places, qreal top, qreal height)
{
    QList<std::pair<qreal, QString>> near;
    for (const Place &place : places) {
        const qreal away = std::max({place.top - (top + height), top - place.bottom, 0.0});
        if (away <= height && !asked_.contains(place.pack))
            near.append({away, place.pack});
    }
    std::stable_sort(near.begin(), near.end(), [](const auto &a, const auto &b) { return a.first < b.first; });
    QStringList packs;
    for (const auto &one : std::as_const(near)) {
        if (underWay_.size() >= AT_ONCE)
            break;
        if (asked_.contains(one.second))
            continue;
        asked_.insert(one.second);
        underWay_.insert(one.second);
        packs.append(one.second);
    }
    return packs;
}

void Bringing::over(const QString &pack, const QString &failed)
{
    underWay_.remove(pack);
    if (!failed.isEmpty())
        failed_.insert(pack, failed);
}

void Bringing::again(const QString &pack)
{
    asked_.remove(pack);
    failed_.remove(pack);
}

void Bringing::lookAt(const Stock &stock)
{
    asked_.removeIf([&](const QString &pack) { return stock.isWhole(pack); });
    failed_.removeIf([&](const QHash<QString, QString>::iterator &one) { return stock.isWhole(one.key()); });
}

int syncLeft(const QJsonObject &status)
{
    if (const int left = copiesLeft(status); left > 0)
        return left;
    return isRemoving(status) ? status["copied"].toInt() : 0;
}

QString syncSentence(const QJsonObject &status, const QJsonArray &accounts)
{
    const QString left = QString::number(syncLeft(status));
    QString out;
    if (copiesLeft(status) > 0) {
        out = textWith("Copying… {} left", left);
    } else if (isRemoving(status)) {
        out = textWith("Removing the copies… {} left", left);
    } else if (status["removing"].toBool()) {
        out = text("Some copies are still to be removed");
    } else if (missing(status) > 0) {
        QStringList lacks;
        const QJsonArray pending = status["pending"].toArray();
        for (const QJsonValue &lack : pending) {
            const QString name = networks::nameFor(lack["network"].toString(), accounts);
            if (const int count = lack["count"].toInt(); count == 1)
                lacks.append(textWith("{} is missing 1 sticker", name));
            else if (count > 1)
                lacks.append(textWith2("{} is missing {} stickers", name, QString::number(count)));
        }
        out = lacks.join(QStringLiteral(" · "));
    } else {
        out = status["enabled"].toBool() ? text("Up to date") : text("Every network already has every sticker");
    }
    if (const int failed = status["failed"].toInt(); failed > 0)
        out += QStringLiteral(" · ") + textWith("{} could not be copied", QString::number(failed));
    return out;
}

QString newAmong(const QList<StickerFolder> &folders, const QStringList &known)
{
    const StickerFolder *last = nullptr;
    for (const StickerFolder &folder : folders)
        if (!folder.fixed && !known.contains(folder.id) && (!last || folder.position >= last->position))
            last = &folder;
    return last ? last->id : QString();
}

} // namespace shelf
