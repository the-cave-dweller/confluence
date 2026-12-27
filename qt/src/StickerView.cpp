// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#include "StickerView.h"

#include "Accounts.h"
#include "Networks.h"
#include "Texts.h"

#include <QFileInfo>
#include <algorithm>
#include <cmath>

namespace {

// The line with the title of a part, the one that says what did not come, and
// what is left free over a section without a heading and under each one.
constexpr qreal TITLE = 26;
constexpr qreal FAILURE = 48;
constexpr qreal GAP = 8;

QVariantMap network(const QString &id, const QJsonArray &accounts)
{
    return {{"id", id}, {"icon", networks::icon(id)}, {"title", networks::nameFor(id, accounts)}};
}

QVariantMap sourceOf(const QString &id, const QJsonArray &accounts)
{
    if (id == QLatin1String("all"))
        return {{"id", id}, {"icon", "networks"}, {"title", text("All networks")}};
    if (id == QLatin1String("own"))
        return {{"id", id}, {"icon", "pictures"}, {"title", text("My stickers")}};
    return network(id, accounts);
}

} // namespace

StickerView::StickerView(QObject *parent)
    : QObject(parent)
    , strip_(new Rows({"tab", "sign", "picture", "label", "title"}, this))
    , lines_(new Rows({"kind", "atY", "high", "section", "part", "title", "face"}, this))
    , tiles_(new Rows({"atX", "atY", "wide", "gap", "sticker", "path", "animated", "favorite", "badges", "isPicked"}, this))
{
    if (!library_)
        return;
    connect(library_, &Library::changed, this, [this] { refresh(false); });
    connect(library_, &Library::groupingChanged, this, [this] {
        filter_.clear();
        refresh(true);
    });
    connect(library_, &Library::cameBack, this, [this] {
        bringing_.forget();
        again_.clear();
        refresh(false);
    });
}

void StickerView::setManaging(bool managing)
{
    managing_ = managing;
    refresh(true);
}

void StickerView::setLooked(bool looked)
{
    if (looked == looked_)
        return;
    looked_ = looked;
    if (library_)
        library_->look(this, looked);
    if (looked && stale_)
        refresh(false);
    else if (looked)
        bring();
    Q_EMIT refreshed();
}

void StickerView::setWidth(qreal width)
{
    if (width == width_)
        return;
    width_ = width;
    settle();
}

void StickerView::setHeight(qreal height)
{
    if (height == height_)
        return;
    height_ = height;
    fill();
    showHead();
    bring();
}

void StickerView::setSide(qreal side)
{
    if (side == side_ || side <= 0)
        return;
    side_ = side;
    settle();
}

void StickerView::setHeadHeight(qreal height)
{
    if (height == headHeight_)
        return;
    headHeight_ = height;
    settle();
}

void StickerView::setTop(qreal top)
{
    if (top == top_)
        return;
    top_ = top;
    // The user went on from where they were brought.
    if (top != aimedTop_)
        aimed_.clear();
    // There is something made beyond what is in sight.
    if (std::abs(top_ - filledTop_) > height_ / 4)
        fill();
    showHead();
    bring();
    Q_EMIT moved();
}

shelf::Look StickerView::look() const
{
    return {source_, shelf::groupingOf(grouping()), filter_, query_, library_->stickerAccounts(), managing_};
}

void StickerView::refresh(bool anew)
{
    if (!library_)
        return;
    // Until it is seen, only that it is no longer right is known.
    stale_ = !looked_;
    if (anew)
        aimed_.clear();
    if (!looked_) {
        if (anew)
            scrollTo(0);
        return;
    }
    const shelf::Stock &stock = library_->stock();
    const QJsonArray &accounts = library_->stickerAccounts();

    const QStringList ids = stock.sources(accounts);
    QVariantList sources;
    if (ids.size() > 1)
        for (const QString &id : ids)
            sources.append(sourceOf(id, accounts));
    const QString source = shelf::settleSource(source_, chosen_, ids);
    if (source != source_) {
        source_ = source;
        chosen_ = false;
        anew = true;
    }
    if (sources != sources_) {
        sources_ = sources;
        Q_EMIT sourcesChanged();
    }

    // Without any stickers there are still emoji. Before the library arrives
    // nothing is decided.
    if (!decided_ && !managing_ && stock.known)
        emoji_ = stock.stickers.isEmpty() && (!stock.packs || stock.packs->isEmpty());

    // The strip stays as it is while something is looked for, or only some are
    // shown.
    shelf::Look all = look();
    all.filter.clear();
    all.query.clear();
    all.managing = false;
    const QList<int> moods = stock.moods(source_);
    const bool favorites = std::any_of(stock.stickers.begin(), stock.stickers.end(), [this](const Sticker &s) { return s.favorite && shelf::holds(source_, s); });
    // What the strip has no longer cannot be taken off there.
    if (filter_ == QLatin1String("favorites") ? !favorites : filter_.startsWith(QLatin1String("mood:")) && !moods.contains(filter_.mid(5).toInt()))
        filter_.clear();
    const bool narrowed = !filter_.isEmpty() || isSearching();
    sections_ = stock.sections(look());
    if (!managing_) {
        const QList<shelf::Section> sections = !stock.known ? QList<shelf::Section>() : narrowed ? stock.sections(all) : sections_;
        QList<Rows::Row> tabs;
        for (const shelf::Tab &tab : shelf::strip(all.grouping, sections, moods, favorites))
            tabs.append({tab.id, {tab.id, tab.icon, tab.picture, tab.label, tab.title}});
        strip_->show(tabs);
    }

    // Only stickers still visible in this network may be acted on.
    if (selecting_) {
        const QStringList visible = shown();
        picked_.intersect(QSet<QString>(visible.cbegin(), visible.cend()));
        if (visible.isEmpty())
            selecting_ = false;
    }
    if (stock.known)
        bringing_.lookAt(stock);

    // What is in sight stays there.
    QString held;
    qreal offset = 0;
    if (const int at = onTop(); !anew && top_ > 0 && at >= 0 && at < blocks_.size()) {
        held = head_.value(QStringLiteral("key")).toString();
        offset = top_ - blocks_[at].body;
    }
    arrange();
    const int at = held.isEmpty() ? -1 : find(held);
    scrollTo(anew ? 0 : at >= 0 ? blocks_[at].body + offset : top_);
    aimedTop_ = top_;
    fill();
    showHead();
    bring();
    Q_EMIT pickedChanged();
    Q_EMIT currentChanged();
    Q_EMIT refreshed();
}

// Where everything lies.
void StickerView::arrange()
{
    blocks_.clear();
    qreal y = 0;
    for (int i = 0; i < sections_.size(); ++i) {
        const shelf::Section &section = sections_[i];
        Block block;
        block.top = y;
        // The one on top stands over what is scrolled.
        y += i == 0 ? 0 : section.headless ? GAP : headHeight_;
        block.body = y;
        for (const shelf::Part &part : section.parts)
            for (const shelf::Part::Lack &lack : part.lacking())
                if (block.failure < 0 && bringing_.hasFailed(lack.pack)) {
                    block.failure = y;
                    block.why = bringing_.failure(lack.pack);
                    y += FAILURE;
                }
        for (const shelf::Part &part : section.parts) {
            Band band{-1, y, y};
            if (!part.title.isEmpty()) {
                band.line = y;
                band.top += TITLE;
            }
            band.bottom = band.top + std::ceil(part.tiles.size() / qreal(columns())) * side_;
            y = band.bottom;
            block.bands.append(band);
        }
        y += GAP;
        block.bottom = y;
        blocks_.append(block);
    }
    if (y != contentHeight_) {
        contentHeight_ = y;
        Q_EMIT contentHeightChanged();
    }
}

void StickerView::settle()
{
    const int at = onTop();
    const qreal offset = at < 0 ? 0 : top_ - blocks_[at].body;
    arrange();
    if (top_ > 0 && at >= 0)
        scrollTo(blocks_[at].body + offset);
    aimedTop_ = top_;
    fill();
    showHead();
    bring();
}

void StickerView::scrollTo(qreal top)
{
    top = qBound(0.0, top, qMax(0.0, contentHeight_ - height_));
    if (top == top_)
        return;
    top_ = top;
    Q_EMIT wentTo(top);
    Q_EMIT moved();
}

int StickerView::find(const QString &section) const
{
    for (int i = 0; i < sections_.size(); ++i)
        if (sections_[i].key == section)
            return i;
    return -1;
}

// The section whose heading is told over the others: the last one that got
// there.
int StickerView::onTop() const
{
    int on = blocks_.isEmpty() ? -1 : 0;
    for (int i = 1; i < blocks_.size() && (blocks_[i].top + blocks_[i].body) / 2 <= top_; ++i)
        on = i;
    return on;
}

QVariantMap StickerView::face(int section) const
{
    const shelf::Section &one = sections_[section];
    QVariantList marks;
    for (const shelf::Mark &mark : one.marks)
        marks.append(QVariantMap{{"network", mark.network}, {"icon", networks::icon(mark.network)}, {"color", networks::colorOf(mark.network)}, {"look", mark.look}, {"tip", mark.tip}});
    const bool offers = (one.key.startsWith(QLatin1String("pack:")) || one.key.startsWith(QLatin1String("folder:")))
        && !shelf::acts(one.about(), managing_, library_->canRenamePacks()).isEmpty();
    return {{"key", one.key}, {"title", one.archived ? one.title + QStringLiteral(" · ") + text("In the archive") : one.title}, {"name", one.title}, {"icon", one.icon},
        {"picture", one.picture}, {"count", one.count}, {"ready", one.ready}, {"archived", one.archived}, {"marks", marks}, {"offers", offers}};
}

void StickerView::showHead()
{
    const int on = onTop();
    const QVariantMap head = on < 0 ? QVariantMap() : face(on);
    if (head != head_) {
        head_ = head;
        Q_EMIT headChanged();
    }
    // The one gone to is the one in sight, also where it is too near the end to
    // get to the top.
    const QString seen = on < 0 ? QString() : !aimed_.isEmpty() && find(aimed_) >= 0 ? aimed_ : sections_[on].key;
    if (seen != seen_) {
        seen_ = seen;
        Q_EMIT currentChanged();
    }
}

// Makes what is in sight and as much again on each side of it, by halves.
void StickerView::fill()
{
    filledTop_ = top_;
    const qreal from = top_ - height_ / 2, to = top_ + height_ * 3 / 2;
    // Only among several networks it has to be told where one is from.
    const bool telling = managing_ ? sources_.size() > 1 : source_ == QLatin1String("all") && sources_.size() > 1;
    const int across = columns();
    const qreal wide = std::floor(width_ / across);
    QList<Rows::Row> lines, tiles;
    for (int i = 0; i < blocks_.size(); ++i) {
        const Block &block = blocks_[i];
        if (block.bottom < from || block.top > to)
            continue;
        const shelf::Section &section = sections_[i];
        if (i > 0 && !section.headless)
            lines.append({section.key, {"head", block.top, headHeight_, section.key, -1, section.title, face(i)}});
        if (block.failure >= 0)
            lines.append({section.key + QStringLiteral(" failure"), {"failure", block.failure, FAILURE, section.key, -1, block.why, QVariantMap()}});
        for (int p = 0; p < block.bands.size(); ++p) {
            const Band &band = block.bands[p];
            const shelf::Part &part = section.parts[p];
            const QString key = section.key + QLatin1Char(' ') + part.pack + QLatin1Char(' ');
            if (band.line >= 0)
                lines.append({key + QStringLiteral("title"), {"title", band.line, TITLE, section.key, p, part.archived ? part.title + QStringLiteral(" · ") + text("In the archive") : part.title, QVariantMap{{"archived", part.archived}}}});
            const int first = qMax(0, int((from - band.top) / side_)) * across;
            for (int at = first; at < part.tiles.size(); ++at) {
                const qreal y = band.top + (at / across) * side_;
                if (y > to)
                    break;
                const shelf::Tile &tile = part.tiles[at];
                QVariantList badges;
                if (telling)
                    for (const QString &id : tile.sticker.networks.mid(0, managing_ ? -1 : 1))
                        badges.append(QVariantMap{{"icon", networks::icon(id)}, {"color", networks::colorOf(id)}});
                tiles.append({key + (tile.gap ? QString::number(at) : QLatin1Char('=') + tile.sticker.id),
                    {std::floor((at % across) * width_ / across), y, wide, tile.gap, tile.sticker.id, tile.sticker.path, tile.sticker.animated, tile.sticker.favorite, badges, picked_.contains(tile.sticker.id)}});
            }
        }
    }
    lines_->show(lines);
    tiles_->show(tiles);
}

// Has the packs downloaded that come near and are not all here.
void StickerView::bring()
{
    if (!looked_ || emoji_ || !library_ || !library_->stock().packs || height_ <= 0 || width_ <= 0)
        return;
    QList<shelf::Place> places;
    for (int i = 0; i < blocks_.size(); ++i) {
        for (int p = 0; p < blocks_[i].bands.size(); ++p) {
            const Band &band = blocks_[i].bands[p];
            for (const shelf::Part::Lack &lack : sections_[i].parts[p].lacking())
                places.append({lack.pack, band.top + (lack.from / columns()) * side_, band.top + ((lack.to - 1) / columns() + 1) * side_});
        }
    }
    const QStringList packs = bringing_.next(places, top_, height_);
    for (const QString &pack : packs) {
        library_->fetchPack(pack, this, [this, pack](const QString &failed) {
            if (again_.remove(pack) && !failed.isEmpty())
                Q_EMIT library_->toast(failed);
            bringing_.over(pack, failed);
            // It says so, and it is the turn of the next one.
            if (!failed.isEmpty())
                settle();
            else
                bring();
        });
    }
}

void StickerView::tryAgain(const QString &section)
{
    const int at = find(section);
    if (at < 0)
        return;
    for (const shelf::Part &part : std::as_const(sections_[at].parts))
        for (const shelf::Part::Lack &lack : part.lacking())
            if (bringing_.hasFailed(lack.pack)) {
                bringing_.again(lack.pack);
                again_.insert(lack.pack);
            }
    settle();
}

QVariantMap StickerView::sourceFace() const
{
    return library_ ? sourceOf(source_, library_->stickerAccounts()) : QVariantMap();
}

void StickerView::setSource(const QString &source)
{
    chosen_ = true;
    // No emoji is of a network: these are its stickers.
    decided_ = decided_ || emoji_;
    if (source == source_ && !emoji_)
        return;
    emoji_ = false;
    source_ = source;
    filter_.clear();
    refresh(true);
}

QString StickerView::grouping() const
{
    return library_ ? library_->grouping() : QStringLiteral("pack");
}

void StickerView::setGrouping(const QString &grouping)
{
    if (emoji_) {
        emoji_ = false;
        decided_ = true;
        refresh(false);
    }
    if (library_ && grouping != this->grouping())
        library_->setGrouping(grouping);
}

void StickerView::setQuery(const QString &query)
{
    if (query == query_)
        return;
    query_ = query;
    // Whoever looks for an emoji stays with them, whatever stickers come.
    if (!query.isEmpty() && emoji_)
        decided_ = true;
    refresh(true);
}

void StickerView::setEmoji(bool emoji)
{
    decided_ = true;
    if (emoji == emoji_)
        return;
    emoji_ = emoji;
    refresh(false);
}

QString StickerView::current() const
{
    return emoji_ ? QStringLiteral("emoji") : seen_;
}

QString StickerView::emptyText() const
{
    return isSearching() ? text("No sticker matches.") : text("No stickers yet. Save the ones you receive, or import pictures and packs with +.");
}

QStringList StickerView::keys() const
{
    QStringList keys;
    for (const shelf::Section &section : sections_)
        keys.append(section.key);
    return keys;
}

void StickerView::turnTo(const QString &tab)
{
    if (tab == QLatin1String("emoji")) {
        setEmoji(true);
        return;
    }
    const bool wasEmoji = emoji_;
    emoji_ = false;
    decided_ = true;
    if (tab.startsWith(QLatin1String("only:"))) {
        const QString filter = tab.mid(5);
        // Again, it is taken off.
        filter_ = wasEmoji || filter != filter_ ? filter : QString();
        refresh(true);
        return;
    }
    // One with nothing among those shown is gone to all the same.
    if (!filter_.isEmpty() && find(tab) < 0) {
        filter_.clear();
        refresh(true);
    } else if (wasEmoji) {
        refresh(false);
    }
    const int at = find(tab);
    if (at < 0)
        return;
    aimed_ = tab;
    aimedTop_ = qBound(0.0, at == 0 ? 0.0 : blocks_[at].body, qMax(0.0, contentHeight_ - height_));
    scrollTo(aimedTop_);
    fill();
    showHead();
    bring();
    Q_EMIT currentChanged();
}

void StickerView::tapMark(const QString &section, const QString &network)
{
    const int at = find(section);
    if (at < 0 || !library_)
        return;
    for (const shelf::Mark &mark : std::as_const(sections_[at].marks)) {
        if (mark.network != network)
            continue;
        const QString key = section + QLatin1Char(' ') + network;
        switch (mark.step) {
        case shelf::Mark::Nothing:
            break;
        case shelf::Mark::PutOn:
            library_->setOnNetwork(section, network, true);
            break;
        case shelf::Mark::TakeOff:
            library_->setOnNetwork(section, network, false, true);
            break;
        case shelf::Mark::Approve:
            Q_EMIT approves(mark.says, section, network);
            break;
        case shelf::Mark::Ask:
            Q_EMIT asks(mark.says, section, network);
            break;
        case shelf::Mark::Tell:
            // It says why at first, and is tried again after that.
            if (told_.remove(key)) {
                library_->setOnNetwork(section, network, true);
            } else {
                told_.insert(key);
                Q_EMIT library_->toast(mark.says);
            }
            break;
        }
        return;
    }
}

QVariantMap StickerView::about(const QString &section, int part) const
{
    const int at = find(section);
    if (at < 0)
        return {};
    const shelf::About about = sections_[at].about(part);
    QVariantList folders;
    const QList<StickerFolder> own = library_->stock().ownFolders();
    for (const StickerFolder &folder : own)
        folders.append(QVariantMap{{"id", folder.id}, {"title", folder.name}});
    return {{"acts", shelf::acts(about, managing_, library_->canRenamePacks())}, {"pack", about.key.startsWith(QLatin1String("pack:")) ? about.key.mid(5) : QString()}, {"folder", about.folder.value_or(QString())},
        {"link", about.link}, {"title", part < 0 ? sections_[at].title : sections_[at].parts.value(part).title}, {"stickers", about.stickers}, {"folders", folders}};
}

void StickerView::setSelecting(bool selecting)
{
    if (selecting == selecting_)
        return;
    selecting_ = selecting;
    if (!selecting)
        picked_.clear();
    fill();
    Q_EMIT pickedChanged();
}

void StickerView::pick(const QString &sticker)
{
    if (!picked_.remove(sticker))
        picked_.insert(sticker);
    selecting_ = true;
    fill();
    Q_EMIT pickedChanged();
}

void StickerView::pickAll(const QStringList &stickers)
{
    picked_.unite(QSet<QString>(stickers.begin(), stickers.end()));
    selecting_ = true;
    fill();
    Q_EMIT pickedChanged();
}

void StickerView::pickShown()
{
    const QStringList all = shown();
    if (all.isEmpty())
        return;
    if (std::all_of(all.cbegin(), all.cend(), [this](const QString &id) { return picked_.contains(id); }))
        setSelecting(false);
    else
        pickAll(all);
}

QStringList StickerView::shown() const
{
    QStringList out;
    QSet<QString> there;
    for (const shelf::Section &section : sections_)
        for (const shelf::Part &part : section.parts)
            for (const shelf::Tile &tile : part.tiles)
                if (!tile.gap && !there.contains(tile.sticker.id)) {
                    there.insert(tile.sticker.id);
                    out.append(tile.sticker.id);
                }
    return out;
}

QVariantMap StickerView::describe(const QString &sticker) const
{
    for (const Sticker &s : library_->all()) {
        if (s.id != sticker)
            continue;
        QStringList about = s.keywords.mid(0, 6);
        if (!s.pack.isEmpty())
            about.append(s.pack);
        QVariantList free;
        const QJsonArray &accounts = library_->stickerAccounts();
        const QStringList linked = networks::forStickers(accounts);
        for (const QString &id : linked)
            if (!s.networks.contains(id))
                free.append(network(id, accounts));
        const bool share = managing_ && s.path.endsWith(QLatin1String(".webp"), Qt::CaseInsensitive) && QFileInfo(s.path).isFile();
        return {{"path", s.path}, {"animated", s.animated}, {"favorite", s.favorite}, {"packName", s.pack},
                {"about", about.join(QStringLiteral("  "))}, {"networks", free}, {"share", share}};
    }
    return {};
}

QVariantList StickerView::targets(bool add) const
{
    QVariantList out;
    const QJsonArray &accounts = library_->stickerAccounts();
    // Only a linked network can take a sticker in.
    const QStringList linked = networks::forStickers(accounts);
    const QStringList offered = add ? linked : library_->stock().networks(accounts);
    for (const QString &id : offered)
        if (id != QLatin1String("whatsapp") || linked.contains(id))
            out.append(network(id, accounts));
    return out;
}
