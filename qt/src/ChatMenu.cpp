// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#include "ChatMenu.h"

#include "Accounts.h"
#include "ChatList.h"
#include "Details.h"
#include "Link.h"
#include "Log.h"
#include "Networks.h"
#include "Rights.h"
#include "Tabs.h"
#include "Texts.h"

#include <QDateTime>
#include <algorithm>
#include <iterator>
#include <utility>

namespace {

// What is lost when a group is left, and what becomes of it in the list.
QString leaving(const QString &what)
{
    return text("You will leave the group.") + QLatin1Char(' ') + what;
}

} // namespace

QList<chatmenu::Entry> chatmenu::entries(const QJsonObject &account, const QJsonObject &chat, const Gates &has)
{
    const auto may = [&](const char *what) { return rights::allows(account, chat, what); };
    const QJsonObject network = account["features"].toObject();
    const bool direct = rights::isDirect(chat), unread = isUnread(chat);
    const QString membership = chat["membership"].toString(QStringLiteral("member"));
    const bool leaves = has.acts && !direct && membership == QLatin1String("member") && may("chat.leave");
    const bool left = membership == QLatin1String("left") || membership == QLatin1String("removed") || membership == QLatin1String("banned");
    const bool deletes = has.chats && network["delete_chat"].toBool();
    // One of the two, by the state it is in.
    const auto either = [&chat](const char *state, Entry undo, Entry act) { return chat[QLatin1String(state)].toBool() ? undo : act; };
    const std::pair<Entry, bool> all[] = {
        {Entry::Read, unread},
        {Entry::Unread, !unread && has.acts},
        {either("pinned", Entry::Unpin, Entry::Pin), has.chats && network["pin"].toBool()},
        {either("muted", Entry::Unmute, Entry::Mute), has.mute},
        {either("archived", Entry::Unarchive, Entry::Archive), has.chats && network["archive"].toBool()},
        {may("chat.clear") ? Entry::Clear : Entry::ClearHere, has.acts},
        {either("blocked", Entry::Unblock, Entry::Block), has.acts && direct && may("chat.block")},
        {Entry::Leave, leaves},
        {Entry::DeleteAndLeave, leaves && deletes},
        {Entry::Delete, deletes && (direct || left)},
        // In a direct chat it is a part of the question about deleting it.
        {Entry::DeleteForEveryone, has.acts && has.chats && !direct && may("chat.delete_all")},
    };
    QList<Entry> out;
    for (const auto &[entry, there] : all)
        if (there)
            out.append(entry);
    return out;
}

QString chatmenu::name(Entry entry)
{
    switch (entry) {
    case Entry::Read:
        return QStringLiteral("read");
    case Entry::Unread:
        return QStringLiteral("unread");
    case Entry::Pin:
        return QStringLiteral("pin");
    case Entry::Unpin:
        return QStringLiteral("unpin");
    case Entry::Mute:
        return QStringLiteral("mute");
    case Entry::Unmute:
        return QStringLiteral("unmute");
    case Entry::Archive:
        return QStringLiteral("archive");
    case Entry::Unarchive:
        return QStringLiteral("unarchive");
    case Entry::Clear:
        return QStringLiteral("clear");
    case Entry::ClearHere:
        return QStringLiteral("clear-here");
    case Entry::Block:
        return QStringLiteral("block");
    case Entry::Unblock:
        return QStringLiteral("unblock");
    case Entry::Leave:
        return QStringLiteral("leave");
    case Entry::DeleteAndLeave:
        return QStringLiteral("delete-and-leave");
    case Entry::Delete:
        return QStringLiteral("delete");
    case Entry::DeleteForEveryone:
        return QStringLiteral("delete-for-everyone");
    }
    return {};
}

QString chatmenu::label(Entry entry)
{
    switch (entry) {
    case Entry::Read:
        return text("Mark as read");
    case Entry::Unread:
        return text("Mark as unread");
    case Entry::Pin:
        return text("Pin");
    case Entry::Unpin:
        return text("Unpin");
    case Entry::Mute:
        return text("Mute");
    case Entry::Unmute:
        return text("Unmute");
    case Entry::Archive:
        return text("Archive");
    case Entry::Unarchive:
        return text("Unarchive");
    case Entry::Clear:
        return text("Clear chat");
    case Entry::ClearHere:
        return text("Clear on this device");
    case Entry::Block:
        return text("Block");
    case Entry::Unblock:
        return text("Unblock");
    case Entry::Leave:
        return text("Leave");
    case Entry::DeleteAndLeave:
        return text("Delete and leave");
    case Entry::Delete:
        return text("Delete chat");
    case Entry::DeleteForEveryone:
        return text("Delete group for everyone");
    }
    return {};
}

QString chatmenu::icon(Entry entry)
{
    switch (entry) {
    case Entry::Read:
        return QStringLiteral("mail-read");
    case Entry::Unread:
        return QStringLiteral("mail-unread");
    case Entry::Pin:
    case Entry::Unpin:
        return QStringLiteral("pin");
    case Entry::Mute:
        return QStringLiteral("bell-off");
    case Entry::Unmute:
        return QStringLiteral("bell");
    case Entry::Archive:
    case Entry::Unarchive:
        return QStringLiteral("folder");
    case Entry::Clear:
    case Entry::ClearHere:
        return QStringLiteral("broom");
    case Entry::Block:
    case Entry::Unblock:
        return QStringLiteral("block");
    case Entry::Leave:
        return QStringLiteral("leave");
    case Entry::DeleteAndLeave:
    case Entry::Delete:
    case Entry::DeleteForEveryone:
        return QStringLiteral("trash");
    }
    return {};
}

bool chatmenu::loses(Entry entry)
{
    switch (entry) {
    case Entry::Clear:
    case Entry::ClearHere:
    case Entry::Block:
    case Entry::Leave:
    case Entry::DeleteAndLeave:
    case Entry::Delete:
    case Entry::DeleteForEveryone:
        return true;
    default:
        return false;
    }
}

QJsonObject chatmenu::request(Entry entry, const QJsonObject &chat, bool everyone)
{
    const QJsonValue id = chat["id"];
    QJsonObject out{{"account", chat["account"]}, {"chat", id}};
    switch (entry) {
    case Entry::Read:
        out["method"] = "mark_read";
        return out;
    case Entry::Unread:
        out["method"] = "set_chat_unread";
        out["unread"] = true;
        return out;
    case Entry::Pin:
    case Entry::Unpin:
        out["method"] = "set_chat_pinned";
        out["pinned"] = entry == Entry::Pin;
        return out;
    case Entry::Mute:
        return {};
    case Entry::Unmute:
        out["method"] = "set_chat_muted";
        out["until"] = QJsonValue::Null;
        out["everyone"] = false;
        return out;
    case Entry::Archive:
    case Entry::Unarchive:
        out["method"] = "set_chat_archived";
        out["archived"] = entry == Entry::Archive;
        return out;
    case Entry::Clear:
    case Entry::ClearHere:
        out["method"] = "clear_chat";
        out["for_everyone"] = everyone && entry == Entry::Clear;
        out["keep_starred"] = false;
        return out;
    case Entry::Block:
    case Entry::Unblock:
        // The other person of a direct chat has its id.
        return {{"method", "set_blocked"}, {"account", chat["account"]}, {"user", id}, {"blocked", entry == Entry::Block}};
    case Entry::Leave:
    case Entry::DeleteAndLeave:
        out["method"] = "leave_chat";
        out["delete"] = entry == Entry::DeleteAndLeave;
        return out;
    case Entry::Delete:
    case Entry::DeleteForEveryone:
        out["method"] = "delete_chat";
        out["for_everyone"] = everyone || entry == Entry::DeleteForEveryone;
        return out;
    }
    return {};
}

QString chatmenu::label(Span span)
{
    switch (span) {
    case Span::Hours8:
        return text("8 hours");
    case Span::Week:
        return text("1 week");
    case Span::Always:
        return text("Always");
    }
    return {};
}

QJsonObject chatmenu::mute(Span span, const QJsonObject &chat, qint64 now)
{
    constexpr qint64 HOUR = 60 * 60 * 1000;
    // Zero is never.
    const qint64 until = span == Span::Hours8 ? now + 8 * HOUR : span == Span::Week ? now + 7 * 24 * HOUR : 0;
    return {{"method", "set_chat_muted"}, {"account", chat["account"]}, {"chat", chat["id"]}, {"until", until}, {"everyone", false}};
}

std::optional<chatmenu::Question> chatmenu::question(Entry entry, const QJsonObject &account, const QJsonObject &chat, const QString &network)
{
    const QString name = chat["name"].toString();
    const auto also = [&](const char *what) { return rights::allows(account, chat, what) ? textWith("Also for {}", name) : QString(); };
    switch (entry) {
    case Entry::Clear:
        return Question{text("Clear this chat?"), textWith("The messages are removed from {} on all your devices.", network), text("Clear"), also("chat.clear_all"), {}};
    case Entry::ClearHere:
        return Question{text("Clear this chat?"), textWith("The messages are removed from this device only. {} keeps them.", network), text("Clear"), {}, {}};
    case Entry::Block:
        return Question{textWith("Block {}?", name), textWith("They will not be able to call you or write to you on {}.", network), text("Block"), {}, {}};
    case Entry::Leave:
        return Question{textWith("Leave {}?", name), leaving(text("It stays in your list.")), text("Leave"), {}, {}};
    case Entry::DeleteAndLeave:
        return Question{textWith("Delete and leave {}?", name), leaving(text("It will be removed from your list on all your devices.")), text("Delete and leave"), {}, {}};
    case Entry::Delete: {
        const QString both = text("It leaves your chat list on {} too. The other side keeps their copy.");
        Question out{text("Delete this chat?"), textWith("It leaves your chat list on {} too. The other side keeps their copy.", network), text("Delete"), {}, {}};
        if (!rights::isDirect(chat))
            return out;
        out.tick = also("chat.delete_all");
        // Its second sentence is no longer true then.
        if (!out.tick.isEmpty())
            out.ticked = both.first(both.indexOf(QLatin1String(". ")) + 2).replace(QLatin1String("{}"), network) + textWith("It is deleted for {} too.", name);
        return out;
    }
    case Entry::DeleteForEveryone:
        return Question{textWith("Delete {} for everyone?", name), leaving(text("The group and its messages are deleted for every member. This cannot be undone.")),
            text("Delete for everyone"), {}, {}};
    default:
        return {};
    }
}

QList<chatmenu::Entry> chatmenu::danger(const QList<Entry> &chat, const Gates &has)
{
    QList<Entry> out;
    if (has.acts)
        std::copy_if(chat.begin(), chat.end(), std::back_inserter(out), [](Entry entry) { return loses(entry) || entry == Entry::Unblock; });
    return out;
}

QStringList chatmenu::ofOpen(const QList<Entry> &chat, bool search, bool keep, bool details)
{
    QStringList out;
    if (search)
        out << QStringLiteral("search") << QStringLiteral("media");
    for (const Entry entry : {Entry::Mute, Entry::Unmute})
        if (chat.contains(entry))
            out << name(entry);
    if (keep)
        out << QStringLiteral("keep-media");
    if (details)
        out << QStringLiteral("details");
    return out << QStringLiteral("appearance");
}

ChatActs::ChatActs(Link *link, Accounts *accounts, ChatList *chats, QObject *parent)
    : QObject(parent)
    , link_(link)
    , accounts_(accounts)
    , chats_(chats)
{
}

chatmenu::Gates ChatActs::gates() const
{
    const auto has = [this](const char *feature) { return link_->has(QString::fromLatin1(feature)); };
    return {.mute = has("mute"), .chats = has("chats"), .acts = has("chat_actions")};
}

QList<chatmenu::Entry> ChatActs::entries(const QJsonObject &chat) const
{
    const QJsonObject account = accounts_->find(chat["account"].toString());
    if (chat.isEmpty() || account.isEmpty())
        return {};
    return chatmenu::entries(account, chat, gates());
}

std::optional<chatmenu::Entry> ChatActs::find(const QJsonObject &chat, const QString &entry) const
{
    for (const chatmenu::Entry one : entries(chat))
        if (chatmenu::name(one) == entry)
            return one;
    return {};
}

QVariantMap ChatActs::rowOf(chatmenu::Entry entry)
{
    return {{"name", chatmenu::name(entry)}, {"text", chatmenu::label(entry)}, {"icon", chatmenu::icon(entry)}, {"danger", chatmenu::loses(entry)}};
}

QVariantList ChatActs::entriesOf(const QString &account, const QString &chat) const
{
    QVariantList out;
    for (const chatmenu::Entry entry : entries(chats_->find({account, chat}))) {
        QVariantMap row = rowOf(entry);
        if (entry == chatmenu::Entry::Mute) {
            QVariantList spans;
            for (const chatmenu::Span span : chatmenu::SPANS)
                spans.append(QVariantMap{{"text", chatmenu::label(span)}});
            row.insert(QStringLiteral("spans"), spans);
        }
        out.append(row);
    }
    return out;
}

QVariantList ChatActs::dangerOf(const QString &account, const QString &chat) const
{
    QVariantList out;
    for (const chatmenu::Entry entry : chatmenu::danger(entries(chats_->find({account, chat})), gates()))
        out.append(rowOf(entry));
    return out;
}

QStringList ChatActs::ofOpen(const QString &account, const QString &chat) const
{
    const auto has = [this](const QString &feature) { return link_->has(feature); };
    return chatmenu::ofOpen(entries(chats_->find({account, chat})), has(QStringLiteral("search")), has(QStringLiteral("storage")),
        details::offered(accounts_->find(account), has));
}

QVariantMap ChatActs::questionOf(const QString &account, const QString &chat, const QString &entry) const
{
    const QJsonObject about = chats_->find({account, chat}), of = accounts_->find(account);
    const std::optional<chatmenu::Entry> what = find(about, entry);
    if (!what)
        return {};
    const QString network = networks::displayName(networks::of(of["protocol"].toString(), about));
    const std::optional<chatmenu::Question> question = chatmenu::question(*what, of, about, network);
    if (!question)
        return {};
    return {{"title", question->title}, {"text", question->body}, {"action", question->accept}, {"tick", question->tick}, {"ticked", question->ticked}};
}

void ChatActs::run(const QString &account, const QString &chat, const QString &entry, bool everyone)
{
    const QJsonObject about = chats_->find({account, chat});
    if (const std::optional<chatmenu::Entry> what = find(about, entry))
        ask(chatmenu::request(*what, about, everyone));
}

void ChatActs::mute(const QString &account, const QString &chat, int span)
{
    const QJsonObject about = chats_->find({account, chat});
    if (span >= 0 && span < int(std::size(chatmenu::SPANS)) && find(about, chatmenu::name(chatmenu::Entry::Mute)))
        ask(chatmenu::mute(chatmenu::SPANS[span], about, QDateTime::currentMSecsSinceEpoch()));
}

void ChatActs::ask(const QJsonObject &request)
{
    if (request.isEmpty())
        return;
    link_->request(request, this, [this, method = request["method"].toString()](const QJsonObject &, const QString &error) {
        if (error.isEmpty())
            return;
        qCWarning(LOG) << "[chats]" << method << "failed:" << error;
        Q_EMIT toast(daemonText(error));
    });
}
