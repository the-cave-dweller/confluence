// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#include "ChatList.h"

#include "Accounts.h"
#include "ChatLine.h"
#include "Link.h"
#include "Log.h"
#include "Networks.h"
#include "Settings.h"
#include "Texts.h"

#include <QDateTime>
#include <QLocale>
#include <algorithm>

namespace {

ChatKey keyOf(const QJsonObject &chat)
{
    return {chat["account"].toString(), chat["id"].toString()};
}

} // namespace

QString ChatList::listTime(qint64 time)
{
    if (time <= 0)
        return {};
    const QDateTime when = QDateTime::fromMSecsSinceEpoch(time), now = QDateTime::currentDateTime();
    if (when.date() == now.date())
        return when.toString(QStringLiteral("HH:mm"));
    if (when.daysTo(now) < 6)
        return QLocale().dayName(when.date().dayOfWeek(), QLocale::ShortFormat);
    return when.toString(QStringLiteral("d/M/yy"));
}

ChatList::ChatList(Link *link, Accounts *accounts, Settings *settings, QObject *parent)
    : QAbstractListModel(parent)
    , link_(link)
    , accounts_(accounts)
    , settings_(settings)
{
    stale_.setSingleShot(true);
    connect(&stale_, &QTimer::timeout, this, [this] { settle(); });
    wait_.setSingleShot(true);
    connect(&wait_, &QTimer::timeout, this, [this] {
        qCInfo(LOG) << "[chats] the list does not wait any longer for the settings";
        publish();
    });
    connect(link, &Link::awayChanged, this, &ChatList::overviewChanged);
    connect(link, &Link::greeted, this, [this] {
        forgetful_ = !link_->has(QStringLiteral("settings"));
        if (forgetful_ && wait_.isActive()) {
            wait_.stop();
            publish();
        }
    });
    if (settings)
        connect(settings, &Settings::changed, this, &ChatList::restore);
    connect(link, &Link::upChanged, this, [this] {
        reported_.clear();
        // Nobody says any more who is writing.
        typing_.clear();
        say({TypingRole});
    });
    connect(link, &Link::event, this, [this](const QJsonObject &event) {
        const QString kind = event["event"].toString();
        if (kind == QLatin1String("chat") || kind == QLatin1String("chat_renamed")) {
            const QJsonObject chat = event["chat"].toObject();
            // The daemon tells in both ways that one has another id.
            if (const QString old = (kind == QLatin1String("chat") ? chat["replaces"] : event["old"]).toString(); !old.isEmpty())
                rename({chat["account"].toString(), old}, chat);
            reported_.insert(keyOf(chat));
            put(chat);
        } else if (kind == QLatin1String("chat_removed")) {
            const ChatKey key(event["account"].toString(), event["chat"].toString());
            reported_.insert(key);
            remove(key);
        } else if (kind == QLatin1String("typing")) {
            setTyping({event["account"].toString(), event["chat"].toString()}, !event["users"].toArray().isEmpty());
        }
    });
    // The network of a chat depends on what the account is.
    connect(accounts, &Accounts::changed, this, [this] {
        say({NetworkRole, NetworkIconRole, NetworkColorRole, ViaRole});
        recheck_ = true;
        stale_.start(0);
    });
    connect(accounts, &Accounts::removed, this, [this](const QString &account) {
        reported_.insert({account, {}});
        const QList<ChatKey> keys = all_.keys();
        for (const ChatKey &key : keys)
            if (key.first == account)
                remove(key);
    });
}

int ChatList::rowCount(const QModelIndex &parent) const
{
    return parent.isValid() ? 0 : int(shown_.size());
}

QVariant ChatList::data(const QModelIndex &index, int role) const
{
    if (!checkIndex(index, CheckIndexOption::IndexIsValid))
        return {};
    const QJsonObject chat = all_.value(shown_[index.row()]);
    switch (role) {
    case AccountRole:
        return chat["account"].toString();
    case ChatRole:
        return chat["id"].toString();
    case NameRole:
        return chat["name"].toString();
    case AvatarRole:
        return chat["avatar"].toString();
    case TimeRole:
        return listTime(chat["last_ts"].toInteger());
    case UnreadRole:
        return chat["unread"].toInt();
    case MutedRole:
        return chat["muted"].toBool();
    case PinnedRole:
        return chat["pinned"].toBool();
    case ArchivedRole:
        return chat["archived"].toBool();
    case FlaggedRole:
        return chat["marked_unread"].toBool() && chat["unread"].toInt() == 0;
    case SenderRole:
        return Preview::of(chat).sender;
    case SignRole:
        return Preview::of(chat).icon;
    case PreviewRole:
        return Preview::of(chat).text;
    case DeletedRole:
        return Preview::of(chat).deleted;
    case DeliveryRole:
        return chatline::delivery(chat, Preview::of(chat));
    case TypingRole:
        return typing_.contains(keyOf(chat));
    case DraftRole:
        return drafts_.value(keyOf(chat));
    case NetworkRole:
        return networkOf(chat);
    case NetworkIconRole:
        if (const QString network = networkOf(chat); !network.isEmpty())
            return networks::iconOf(network);
        return QString();
    case NetworkColorRole:
        return networks::colorOf(networkOf(chat));
    case ViaRole:
        return via(chat);
    }
    return {};
}

QString ChatList::networkOf(const QJsonObject &chat) const
{
    return networks::of(accounts_->find(chat["account"].toString())["protocol"].toString(), chat);
}

QString ChatList::via(const QJsonObject &chat) const
{
    if (searching() || overview_.sharing(choice_.tab).isEmpty())
        return {};
    const QJsonObject account = accounts_->find(chat["account"].toString());
    return networks::isBridged(account["protocol"].toString(), chat) ? textWith("via {}", networks::shortLabel(account, accounts_->raw())) : QString();
}

QString ChatList::icon() const
{
    return networks::iconOf(choice_.tab);
}

QString ChatList::tabName() const
{
    return choice_.tab.isEmpty() ? QString() : networks::displayName(choice_.tab);
}

QStringList ChatList::accountsOfTab() const
{
    QStringList out;
    if (!choice_.account.isEmpty())
        out.append(choice_.account);
    for (const Overview::Tab &tab : overview_.tabs)
        if (tab.network == choice_.tab)
            out += tab.accounts;
    return out;
}

QVariantMap ChatList::measure(bool narrow, bool compact) const
{
    const chatline::Measure measure = chatline::measure(narrow, compact);
    return {{"avatar", measure.avatar}, {"height", measure.height}};
}

QHash<int, QByteArray> ChatList::roleNames() const
{
    return {{AccountRole, "account"}, {ChatRole, "chat"}, {NameRole, "name"}, {AvatarRole, "avatar"}, {TimeRole, "time"}, {UnreadRole, "unread"},
        {MutedRole, "muted"}, {PinnedRole, "pinned"}, {ArchivedRole, "archived"}, {FlaggedRole, "flagged"}, {SenderRole, "sender"}, {SignRole, "sign"},
        {PreviewRole, "preview"}, {DeletedRole, "deleted"}, {DeliveryRole, "delivery"}, {TypingRole, "typing"}, {DraftRole, "draft"}, {NetworkRole, "network"},
        {NetworkIconRole, "networkIcon"}, {NetworkColorRole, "networkColor"}, {ViaRole, "via"}};
}

bool ChatList::shows(const QJsonObject &chat) const
{
    if (searching())
        return hits_.value(keyOf(chat)) != search::Hit::None;
    const QString network = choice_.tab.isEmpty() ? QString() : networkOf(chat);
    return archive_ ? choice_.archives(chat, network) : choice_.shows(chat, network, keyOf(chat) == opened_);
}

bool ChatList::before(const QJsonObject &a, const QJsonObject &b) const
{
    // Those found by their name go first.
    if (const search::Hit ha = hits_.value(keyOf(a)), hb = hits_.value(keyOf(b)); ha != hb)
        return ha > hb;
    const bool pa = a["pinned"].toBool(), pb = b["pinned"].toBool();
    if (pa != pb)
        return pa;
    // Those of the same time are always in the same order.
    const qint64 ta = a["last_ts"].toInteger(), tb = b["last_ts"].toInteger();
    return ta != tb ? ta > tb : keyOf(a) < keyOf(b);
}

ChatKey ChatList::calledNow(ChatKey key) const
{
    for (auto next = moved_.constFind(key); next != moved_.cend(); next = moved_.constFind(key))
        key = *next;
    return key;
}

void ChatList::rename(const ChatKey &old, const QJsonObject &chat)
{
    const ChatKey key = keyOf(chat);
    if (old == key || moved_.value(old) == key)
        return;
    qCInfo(LOG) << "[chats] a chat goes on under another id";
    moved_.remove(key);
    moved_.insert(old, key);
    // The list may be on its way, from before this.
    reported_.insert(old);
    missing_.remove(old);
    all_.insert(key, chat);
    if (shown_.contains(old)) {
        // The row stays where it is, and is the only one.
        if (const int spare = int(shown_.indexOf(key)); spare >= 0) {
            beginRemoveRows({}, spare, spare);
            shown_.removeAt(spare);
            endRemoveRows();
        }
        shown_[shown_.indexOf(old)] = key;
    }
    all_.remove(old);
    hits_.remove(old);
    if (typing_.contains(old))
        typing_.insert(key, typing_.take(old));
    if (opened_ == old)
        opened_ = key;
    Q_EMIT renamed(old, key);
}

void ChatList::put(const QJsonObject &chat)
{
    const ChatKey key = keyOf(chat);
    moved_.remove(key);
    all_.insert(key, chat);
    if (searching())
        hits_.insert(key, search::hit(chat, wanted_));
    const bool shown = shown_.contains(key);
    place(key);
    if (const int at = int(shown_.indexOf(key)); shown && at >= 0)
        Q_EMIT dataChanged(index(at), index(at));
    stale_.start(0);
    tell(chat);
}

void ChatList::tell(const QJsonObject &chat)
{
    Q_EMIT updated(chat);
    if (const ChatKey key = keyOf(chat); missing_.remove(key))
        Q_EMIT emptied(key);
}

void ChatList::tellRemoved(const ChatKey &key)
{
    missing_.insert(key);
    Q_EMIT removed(key);
    QTimer::singleShot(goneMs, this, [this, key] {
        if (missing_.remove(key))
            Q_EMIT gone(key);
    });
}

void ChatList::place(const ChatKey &key)
{
    const QJsonObject chat = all_.value(key);
    const int from = int(shown_.indexOf(key));
    if (chat.isEmpty() || !shows(chat)) {
        if (from >= 0) {
            beginRemoveRows({}, from, from);
            shown_.removeAt(from);
            endRemoveRows();
        }
        return;
    }
    // Among the others.
    int to = 0;
    for (const ChatKey &other : std::as_const(shown_))
        if (other != key && before(all_.value(other), chat))
            ++to;
    if (from < 0) {
        beginInsertRows({}, to, to);
        shown_.insert(to, key);
        endInsertRows();
    } else if (from != to) {
        beginMoveRows({}, from, from, {}, to > from ? to + 1 : to);
        shown_.move(from, to);
        endMoveRows();
    }
}

void ChatList::remove(const ChatKey &key)
{
    if (!all_.remove(key))
        return;
    hits_.remove(key);
    typing_.remove(key);
    place(key);
    if (key == opened_)
        opened_ = {};
    stale_.start(0);
    tellRemoved(key);
}

void ChatList::admit(const QJsonObject &chat)
{
    if (!all_.contains(keyOf(chat)))
        put(chat);
}

void ChatList::replace(const QJsonArray &chats)
{
    const QHash<ChatKey, QJsonObject> old = std::exchange(all_, {});
    for (const QJsonValue &value : chats) {
        const QJsonObject chat = value.toObject();
        if (const ChatKey key = keyOf(chat); !reported_.contains(key) && !reported_.contains({key.first, {}}))
            all_.insert(key, chat);
    }
    for (auto it = old.begin(); it != old.end(); ++it)
        if (reported_.contains(it.key()))
            all_.insert(it.key(), it.value());
    for (auto it = all_.cbegin(); it != all_.cend(); ++it)
        moved_.remove(it.key());
    if (!all_.contains(opened_))
        opened_ = {};
    look();
    if (!std::exchange(loaded_, true))
        awaitSettings();
    settle(true);
    for (auto it = old.begin(); it != old.end(); ++it)
        if (!all_.contains(it.key()))
            tellRemoved(it.key());
    for (const QJsonObject &chat : std::as_const(all_))
        tell(chat);
    Q_EMIT listed();
}

void ChatList::rebuild(bool other)
{
    QList<ChatKey> shown;
    for (auto it = all_.cbegin(); it != all_.cend(); ++it)
        if (shows(it.value()))
            shown.append(it.key());
    std::sort(shown.begin(), shown.end(), [this](const ChatKey &a, const ChatKey &b) { return before(all_.value(a), all_.value(b)); });
    if (!other && shown == shown_)
        return;
    beginResetModel();
    shown_ = shown;
    endResetModel();
}

void ChatList::say(const QList<int> &roles)
{
    if (!shown_.isEmpty())
        Q_EMIT dataChanged(index(0), index(int(shown_.size()) - 1), roles);
}

// Has the search look at every chat.
void ChatList::look()
{
    hits_.clear();
    if (searching())
        for (auto it = all_.cbegin(); it != all_.cend(); ++it)
            hits_.insert(it.key(), search::hit(it.value(), wanted_));
}

void ChatList::setTyping(const ChatKey &key, bool typing)
{
    if (!typing) {
        if (typing_.remove(key))
            sayTyping(key);
        return;
    }
    const bool news = !typing_.contains(key);
    typing_[key] = ++told_;
    if (news)
        sayTyping(key);
    QTimer::singleShot(typingMs, this, [this, key, told = told_] {
        if (const ChatKey now = calledNow(key); typing_.value(now) == told)
            setTyping(now, false);
    });
}

void ChatList::sayTyping(const ChatKey &key)
{
    if (const int at = int(shown_.indexOf(key)); at >= 0)
        Q_EMIT dataChanged(index(at), index(at), {TypingRole});
}

void ChatList::setDraft(const ChatKey &key, const QString &line)
{
    if (line == drafts_.value(key))
        return;
    if (line.isEmpty())
        drafts_.remove(key);
    else
        drafts_.insert(key, line);
    if (const int at = int(shown_.indexOf(key)); at >= 0)
        Q_EMIT dataChanged(index(at), index(at), {DraftRole});
}

void ChatList::setQuery(const QString &query)
{
    if (query == query_)
        return;
    query_ = query;
    if (const QString wanted = search::wanted(query); wanted != wanted_) {
        wanted_ = wanted;
        look();
        rebuild(true);
    }
    Q_EMIT queryChanged();
    Q_EMIT overviewChanged();
}

bool ChatList::loaded() const
{
    return loaded_ && accounts_->loaded();
}

void ChatList::setLoaded()
{
    if (std::exchange(loaded_, true))
        return;
    awaitSettings();
    settle();
}

// So that the list comes up as it was left the last time.
void ChatList::awaitSettings()
{
    if (settings_ && !chosen_ && !forgetful_)
        wait_.start(settingsMs);
}

QString ChatList::state() const
{
    if (wait_.isActive())
        return QStringLiteral("loading");
    // What was told once stays, also while the daemon is away.
    if (!all_.isEmpty())
        return !searching() && !archive_ && (choice_.unread || choice_.groups) && shown_.isEmpty() ? QStringLiteral("nothing") : QStringLiteral("list");
    if (link_->away())
        return QStringLiteral("away");
    if (!loaded())
        return QStringLiteral("loading");
    return accounts_->empty() ? QStringLiteral("no-accounts") : QStringLiteral("no-chats");
}

void ChatList::settle(bool other)
{
    stale_.stop();
    overview_ = Overview::of(accounts_->raw(), all_.values());
    const Choice before = choice_;
    if (later_) {
        choice_ = *later_;
        // One that a notification opened has to be in the list.
        if (const auto chat = all_.constFind(opened_); chat != all_.cend())
            choice_ = choice_.revealing(*chat, networkOf(*chat), true);
        if (loaded())
            later_.reset();
    }
    choice_ = overview_.settle(choice_);
    archived_ = choice_.archived(all_.values(), [this](const QJsonObject &chat) { return networkOf(chat); });
    // The last one has left it.
    if (archive_ && archived_.chats == 0 && loaded()) {
        archive_ = false;
        recheck_ = true;
    }
    if (std::exchange(recheck_, false) || other || choice_ != before)
        rebuild(other);
    publish();
}

void ChatList::publish()
{
    QVariantList tabs, sharing;
    QVariantMap counts{{QString(), overview_.unread}};
    if (overview_.hasTabs())
        tabs.append(QVariantMap{{"id", QString()}, {"name", text("All")}, {"icon", networks::iconOf({})}});
    for (const Overview::Tab &tab : std::as_const(overview_.tabs)) {
        counts.insert(tab.network, tab.unread);
        if (overview_.hasTabs())
            tabs.append(QVariantMap{{"id", tab.network}, {"name", networks::displayName(tab.network)}, {"icon", networks::iconOf(tab.network)}});
    }
    const QStringList accounts = overview_.sharing(choice_.tab);
    if (!accounts.isEmpty())
        sharing.append(QVariantMap{{"id", QString()}, {"name", text("All")}});
    for (const QString &id : accounts)
        sharing.append(QVariantMap{{"id", id}, {"name", networks::shortLabel(accounts_->find(id), accounts_->raw())}});

    counts_ = counts;
    // Their buttons are made anew with them.
    const bool otherTabs = tabs != tabs_, otherSharing = sharing != sharing_;
    tabs_ = tabs;
    sharing_ = sharing;
    if (otherTabs)
        Q_EMIT tabsChanged();
    if (otherSharing) {
        say({ViaRole});
        Q_EMIT sharingChanged();
    }
    Q_EMIT overviewChanged();
}

// Shows the chats that were chosen the last time, once.
void ChatList::restore()
{
    if (!settings_->known())
        return;
    kept_ = Choice::remembered(settings_->value(QStringLiteral("interface")).toMap());
    if (std::exchange(chosen_, true))
        return;
    wait_.stop();
    later_ = kept_;
    recheck_ = true;
    settle();
}

void ChatList::choose(const Choice &next)
{
    chosen_ = true;
    later_.reset();
    wait_.stop();
    const Choice before = choice_;
    // That is a choice of the list, and not of the archive.
    const bool back = std::exchange(archive_, false);
    recheck_ |= back;
    if (next != before) {
        opened_ = {};
        choice_ = next;
        recheck_ = true;
    }
    settle();
    if (next != before || back)
        Q_EMIT chosen();
    if (!settings_ || !link_->has(QStringLiteral("settings")))
        return;
    if (const QJsonObject changes = next.changes(before, kept_); !changes.isEmpty()) {
        kept_ = next;
        settings_->remember(QStringLiteral("interface"), changes);
    }
}

void ChatList::setArchive(bool on)
{
    if (on == archive_)
        return;
    archive_ = on;
    recheck_ = true;
    settle();
    Q_EMIT chosen();
}

void ChatList::setTab(const QString &tab)
{
    Choice next = choice_;
    if (tab != next.tab)
        next.account.clear();
    next.tab = tab;
    choose(next);
}

void ChatList::setAccount(const QString &account)
{
    Choice next = choice_;
    next.account = account;
    choose(next);
}

void ChatList::setUnreadOnly(bool on)
{
    Choice next = choice_;
    next.unread = on;
    choose(next);
}

void ChatList::setGroupsOnly(bool on)
{
    Choice next = choice_;
    next.groups = on;
    choose(next);
}

void ChatList::showAll()
{
    Choice next = choice_;
    next.unread = next.groups = false;
    choose(next);
}

void ChatList::goTo(int place)
{
    if (const std::optional<QString> tab = overview_.at(place); tab && overview_.hasTabs())
        setTab(*tab);
}

void ChatList::goBeside(bool forward)
{
    if (overview_.hasTabs())
        setTab(overview_.beside(choice_.tab, forward));
}

QVariantMap ChatList::beside(const QString &account, const QString &chat, bool forward) const
{
    const qsizetype open = shown_.indexOf(ChatKey(account, chat)), row = open < 0 ? 0 : forward ? open + 1 : open - 1;
    if (row < 0 || row >= shown_.size())
        return {};
    return {{"row", int(row)}, {"account", shown_[row].first}, {"chat", shown_[row].second}};
}

void ChatList::reveal(const ChatKey &key)
{
    const auto chat = all_.constFind(key);
    if (chat != all_.cend() && !(*chat)["archived"].toBool())
        setArchive(false);
    // While the remembered choice waits, `settle` does it for the chat that is
    // opened, as this one is about to be.
    if (chat == all_.cend() || later_)
        return;
    const Choice next = choice_.revealing(*chat, networkOf(*chat), key == opened_);
    if (next == choice_)
        return;
    choice_ = next;
    recheck_ = true;
    settle();
}

void ChatList::setOpened(const ChatKey &key)
{
    const ChatKey before = std::exchange(opened_, key);
    // That one may have been there for that alone.
    if (before != key) {
        place(before);
        stale_.start(0);
    }
}

void ChatList::refreshTimes()
{
    say({TimeRole});
}
