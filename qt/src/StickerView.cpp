// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#include "StickerView.h"

#include "Accounts.h"
#include "Networks.h"
#include "Texts.h"

namespace {

// Recently used stickers shown in their tab.
constexpr int RECENT_LIMIT = 40;

// Emotion categories, told by the emojis a sticker stands for: the emoji of
// the tab, its name and the emojis that belong to it. As in the GTK panel.
struct Mood {
    const char *emoji, *name, *members;
};
constexpr Mood MOODS[] = {
    {"❤", QT_TR_NOOP("Love"), "❤😍🥰😘💕💖💗💓💞💘💝😻🫶💋♥🩷💜💙💚🧡💛🤍🖤💑💏"},
    {"😂", QT_TR_NOOP("Happy"), "😀😃😄😁😆😂🤣😊🙂😉😎🤩😋😛😜🤪😺😸😹🙃☺😇🤭😅"},
    {"😢", QT_TR_NOOP("Sad"), "😢😭😞😔😟🙁☹😿🥺😥😓😩😫💔😪🥲"},
    {"😠", QT_TR_NOOP("Angry"), "😠😡🤬😤👿💢😾🙄😒🖕"},
    {"🎉", QT_TR_NOOP("Celebration"), "🎉🥳🎊🎂🎈🍾🥂🎁🏆👏🙌💃🕺✨🎆🎇"},
    {"👋", QT_TR_NOOP("Greetings"), "👋🤗🙏🤝👍🫡✌🤙💪😴🌙☀🌅🫂"},
};

// Emojis compare without the variation selector and skin tone they may
// carry, which networks add or leave out freely.
QList<uint> plain(const QString &text)
{
    QList<uint> out;
    const QList<uint> points = text.toUcs4();
    for (uint c : points)
        if (c != 0xfe0f && !(c >= 0x1f3fb && c <= 0x1f3ff))
            out.append(c);
    return out;
}

QString plainText(const QString &text)
{
    const QList<uint> points = plain(text);
    return QString::fromUcs4(reinterpret_cast<const char32_t *>(points.constData()), points.size());
}

bool inMood(const Sticker &sticker, int mood)
{
    static const QList<QList<uint>> members = [] {
        QList<QList<uint>> out;
        for (const Mood &m : MOODS)
            out.append(QString::fromUtf8(m.members).toUcs4());
        return out;
    }();
    for (const QString &word : sticker.keywords)
        for (uint c : plain(word))
            if (members[mood].contains(c))
                return true;
    return false;
}

QVariantMap network(const QString &id, const QJsonArray &accounts)
{
    return {{"id", id}, {"icon", networks::icon(id)}, {"title", networks::nameFor(id, accounts)}};
}

} // namespace

StickerView::StickerView(QObject *parent)
    : QAbstractListModel(parent)
{
    if (library_)
        connect(library_, &Library::changed, this, &StickerView::refresh);
    refresh();
}

int StickerView::rowCount(const QModelIndex &parent) const
{
    return parent.isValid() ? 0 : count();
}

QHash<int, QByteArray> StickerView::roleNames() const
{
    return {{IdRole, "sticker"}, {PathRole, "path"}, {AnimatedRole, "animated"}, {FavoriteRole, "favorite"}, {IconsRole, "icons"}, {PickedRole, "isPicked"}};
}

QVariant StickerView::data(const QModelIndex &index, int role) const
{
    if (!checkIndex(index, CheckIndexOption::IndexIsValid))
        return {};
    const Sticker &s = shown_[index.row()];
    switch (role) {
    case IdRole:
        return s.id;
    case PathRole:
        return s.path;
    case AnimatedRole:
        return s.animated;
    case FavoriteRole:
        return s.favorite;
    case IconsRole: {
        QStringList icons;
        for (const QString &network : s.networks)
            icons.append(networks::icon(network));
        return icons;
    }
    case PickedRole:
        return picked_.contains(s.id);
    }
    return {};
}

QStringList StickerView::networks() const
{
    // Every one that is linked or has stickers.
    QStringList out = networks::linked(library_->accounts()->raw());
    for (const Sticker &s : library_->all())
        for (const QString &network : s.networks)
            if (!out.contains(network))
                out.append(network);
    return out;
}

QList<Sticker> StickerView::inSource() const
{
    QList<Sticker> out;
    for (const Sticker &s : library_->all())
        if (source_ == QLatin1String("all") || (source_ == QLatin1String("own") ? s.networks.isEmpty() : s.networks.contains(source_)))
            out.append(s);
    return out;
}

bool StickerView::matches(const Sticker &sticker, const QString &query) const
{
    if (sticker.pack.contains(query, Qt::CaseInsensitive))
        return true;
    for (const QString &word : sticker.keywords)
        if (plainText(word).contains(query, Qt::CaseInsensitive))
            return true;
    // A category's name finds the stickers of that category.
    for (int i = 0; i < int(std::size(MOODS)); ++i) {
        const QString name = QString::fromUtf8(MOODS[i].name);
        if ((name.startsWith(query, Qt::CaseInsensitive) || text(name).startsWith(query, Qt::CaseInsensitive)) && inMood(sticker, i))
            return true;
    }
    for (const QString &network : sticker.networks)
        if (networks::nameFor(network, library_->accounts()->raw()).startsWith(query, Qt::CaseInsensitive))
            return true;
    return false;
}

void StickerView::refresh()
{
    if (!library_)
        return;
    const QJsonArray &accounts = library_->accounts()->raw();

    sources_.clear();
    const QStringList known = networks();
    for (const QString &id : known)
        sources_.append(network(id, accounts));
    if (std::any_of(library_->all().begin(), library_->all().end(), [](const Sticker &s) { return s.networks.isEmpty(); }))
        sources_.append(QVariantMap{{"id", "own"}, {"icon", "pictures"}, {"title", text("My stickers")}});
    if (managing_ || sources_.size() > 1)
        sources_.prepend(QVariantMap{{"id", "all"}, {"icon", "networks"}, {"title", text("All networks")}});
    // The one the user chose stays while it is there. Otherwise the first: the
    // only network at first, and all of them once stickers are imported, which
    // would not show under that network.
    chosen_ = chosen_ && std::any_of(sources_.cbegin(), sources_.cend(), [this](const QVariant &s) { return s.toMap()["id"].toString() == source_; });
    if (!chosen_)
        source_ = sources_.isEmpty() ? QStringLiteral("all") : sources_.first().toMap()["id"].toString();
    if (sources_.size() < 2)
        sources_.clear();

    const QList<Sticker> view = inSource();
    packs_.clear();
    for (const Sticker &s : view)
        if (!s.pack.isEmpty() && !packs_.contains(s.pack))
            packs_.append(s.pack);
    packs_.sort(Qt::CaseInsensitive);

    tabs_ = {QVariantMap{{"id", "recent"}, {"icon", "clock"}, {"title", text("Recent")}},
        QVariantMap{{"id", "favorites"}, {"icon", "star"}, {"title", text("Favourites")}},
        QVariantMap{{"id", "everything"}, {"icon", "grid"}, {"title", text("All stickers")}}};
    if (!managing_)
        tabs_.prepend(QVariantMap{{"id", "emoji"}, {"icon", "emoji"}, {"title", text("Emoji")}});
    for (int i = 0; i < int(std::size(MOODS)); ++i)
        if (std::any_of(view.begin(), view.end(), [i](const Sticker &s) { return inMood(s, i); }))
            tabs_.append(QVariantMap{{"id", QStringLiteral("mood:%1").arg(i)}, {"label", QString::fromUtf8(MOODS[i].emoji)}, {"title", text(QString::fromUtf8(MOODS[i].name))}});
    for (const QString &pack : std::as_const(packs_))
        tabs_.append(QVariantMap{{"id", QStringLiteral("pack:") + pack}, {"label", pack}, {"title", pack}});
    if (!decided_ || std::none_of(tabs_.cbegin(), tabs_.cend(), [this](const QVariant &t) { return t.toMap()["id"].toString() == tab_; })) {
        // Open on what is most likely wanted and not empty.
        const bool used = std::any_of(view.begin(), view.end(), [](const Sticker &s) { return s.lastUsed > 0; });
        const bool liked = std::any_of(view.begin(), view.end(), [](const Sticker &s) { return s.favorite; });
        // Without any there are still emoji. Before the library arrives nothing
        // is decided.
        decided_ = managing_ || !view.isEmpty();
        tab_ = managing_ ? QStringLiteral("everything")
            : !decided_  ? QStringLiteral("emoji")
            : used       ? QStringLiteral("recent")
            : liked      ? QStringLiteral("favorites")
                         : QStringLiteral("everything");
    }

    QList<Sticker> shown;
    const QString query = plainText(query_.trimmed());
    for (const Sticker &s : view) {
        bool wanted = true;
        if (!query.isEmpty())
            wanted = matches(s, query);
        else if (tab_ == QLatin1String("recent"))
            wanted = s.lastUsed > 0 && shown.size() < RECENT_LIMIT; // the daemon lists the last used first
        else if (tab_ == QLatin1String("favorites"))
            wanted = s.favorite;
        else if (tab_.startsWith(QLatin1String("mood:")))
            wanted = inMood(s, tab_.mid(5).toInt());
        else if (tab_.startsWith(QLatin1String("pack:")))
            wanted = s.pack == tab_.mid(5);
        if (wanted)
            shown.append(s);
    }
    QSet<QString> alive;
    for (const Sticker &s : library_->all())
        alive.insert(s.id);
    picked_.intersect(alive);
    // Most changes in the daemon leave what is shown as it was.
    if (shown != shown_) {
        beginResetModel();
        shown_ = shown;
        endResetModel();
    }
    Q_EMIT pickedChanged();
    Q_EMIT refreshed();
}

QString StickerView::emptyText() const
{
    if (!query_.trimmed().isEmpty())
        return text("No sticker matches.");
    if (tab_ == QLatin1String("recent"))
        return text("The stickers you send appear here.");
    if (tab_ == QLatin1String("favorites"))
        return text("Hold a sticker to add it to your favourites.");
    return text("No stickers yet. Save the ones you receive, or import pictures and packs with +.");
}

void StickerView::setManaging(bool managing)
{
    managing_ = managing;
    // Chosen again: the panel and the manager open on different ones.
    decided_ = false;
    refresh();
}

void StickerView::setSource(const QString &source)
{
    chosen_ = true;
    // No emoji is of a network: these are its stickers.
    const bool emoji = tab_ == QLatin1String("emoji");
    if (source == source_ && !emoji)
        return;
    source_ = source;
    if (managing_ || emoji)
        tab_ = QStringLiteral("everything");
    decided_ = !emoji;
    refresh();
}

void StickerView::setTab(const QString &tab)
{
    decided_ = true;
    if (tab == tab_)
        return;
    tab_ = tab;
    refresh();
}

void StickerView::setQuery(const QString &query)
{
    if (query == query_)
        return;
    query_ = query;
    // Whoever looks for an emoji stays with them, whatever stickers come.
    if (!query.isEmpty() && tab_ == QLatin1String("emoji"))
        decided_ = true;
    refresh();
}

void StickerView::pick(const QString &sticker)
{
    if (!picked_.remove(sticker))
        picked_.insert(sticker);
    for (int i = 0; i < count(); ++i)
        if (shown_[i].id == sticker)
            Q_EMIT dataChanged(index(i), index(i), {PickedRole});
    Q_EMIT pickedChanged();
}

void StickerView::pickShown()
{
    if (shown_.isEmpty())
        return;
    if (std::all_of(shown_.cbegin(), shown_.cend(), [this](const Sticker &s) { return picked_.contains(s.id); })) {
        unpick();
        return;
    }
    for (const Sticker &s : std::as_const(shown_))
        picked_.insert(s.id);
    Q_EMIT dataChanged(index(0), index(count() - 1), {PickedRole});
    Q_EMIT pickedChanged();
}

void StickerView::unpick()
{
    picked_.clear();
    if (!shown_.isEmpty())
        Q_EMIT dataChanged(index(0), index(count() - 1), {PickedRole});
    Q_EMIT pickedChanged();
}

QStringList StickerView::shown() const
{
    QStringList out;
    for (const Sticker &s : shown_)
        out.append(s.id);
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
        const QJsonArray &accounts = library_->accounts()->raw();
        const QStringList linked = networks::linked(accounts);
        for (const QString &id : linked)
            if (!s.networks.contains(id))
                free.append(network(id, accounts));
        return {{"path", s.path}, {"animated", s.animated}, {"favorite", s.favorite}, {"about", about.join(QStringLiteral("  "))}, {"networks", free}};
    }
    return {};
}

QVariantList StickerView::targets(bool add) const
{
    QVariantList out;
    const QJsonArray &accounts = library_->accounts()->raw();
    // Only a linked network can take a sticker in.
    const QStringList offered = add ? networks::linked(accounts) : networks();
    for (const QString &id : offered)
        out.append(network(id, accounts));
    return out;
}
