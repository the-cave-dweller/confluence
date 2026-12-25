// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#include "Details.h"

#include "Accounts.h"
#include "ChatMenu.h"
#include "Conversation.h"
#include "Head.h"
#include "Link.h"
#include "Log.h"
#include "Networks.h"
#include "Rights.h"
#include "Texts.h"

#include <algorithm>
#include <utility>

using details::Section;

QString details::name(Section section)
{
    switch (section) {
    case Section::Topic:
        return QStringLiteral("topic");
    case Section::Address:
        return QStringLiteral("address");
    case Section::About:
        return QStringLiteral("about");
    case Section::Presence:
        return QStringLiteral("presence");
    case Section::Media:
        return QStringLiteral("media");
    case Section::Mute:
        return QStringLiteral("mute");
    case Section::Keep:
        return QStringLiteral("keep");
    case Section::Search:
        return QStringLiteral("search");
    case Section::Members:
        return QStringLiteral("members");
    case Section::Danger:
        return QStringLiteral("danger");
    }
    return {};
}

bool details::offered(const QJsonObject &account, const Has &has)
{
    return has(QStringLiteral("details")) && account["features"]["details"].toBool();
}

bool details::may(const QJsonObject &account, const QJsonObject &chat, const char *what, const Has &has)
{
    const bool inside = !rights::isDirect(chat) && chat["membership"].toString(QStringLiteral("member")) == QLatin1String("member");
    return has(QStringLiteral("caps")) && inside && rights::allows(account, chat, what);
}

QList<Section> details::sections(const QJsonObject &account, const QJsonObject &chat, const QJsonObject &details, const Has &has)
{
    const bool direct = rights::isDirect(chat), known = !details.isEmpty();
    const auto mayDo = [&](const char *what) { return may(account, chat, what, has); };
    const auto said = [&details](const char *what) { return !details[QLatin1String(what)].toString().trimmed().isEmpty(); };
    const bool there = !head::presence(chat, details).isEmpty(), people = there || !details["members"].toArray().isEmpty();
    const bool search = has(QStringLiteral("search")), mute = has(QStringLiteral("mute"));
    const chatmenu::Gates gates{.mute = mute, .chats = has(QStringLiteral("chats")), .acts = has(QStringLiteral("chat_actions"))};
    const std::pair<Section, bool> all[] = {
        {Section::Topic, !direct && known && (said("topic") || mayDo("admin.description"))},
        {Section::Address, direct && said("address")},
        {Section::About, direct && said("topic")},
        {Section::Presence, direct && there},
        {Section::Media, search},
        {Section::Mute, mute},
        {Section::Keep, has(QStringLiteral("storage"))},
        {Section::Search, search},
        {Section::Members, !direct && known && (people || mayDo("admin.add"))},
        {Section::Danger, !chatmenu::danger(chatmenu::entries(account, chat, gates), gates).isEmpty()},
    };
    QList<Section> out;
    for (const auto &[section, shown] : all)
        if (shown)
            out.append(section);
    return out;
}

bool details::isNumber(const QString &address)
{
    const auto isDigit = [](QChar c) { return c >= QLatin1Char('0') && c <= QLatin1Char('9'); };
    return std::count_if(address.begin(), address.end(), isDigit) >= 3
        && std::all_of(address.begin(), address.end(), [&](QChar c) { return isDigit(c) || c.isSpace() || QStringView(u"+-./()").contains(c); });
}

QString details::refusals(const QJsonObject &result, const std::function<QString(const QString &)> &name)
{
    QStringList lines;
    const QJsonArray refused = result["refused"].toArray();
    for (const QJsonValue &one : refused) {
        const QString who = name(one[0].toString()), why = daemonText(one[1].toString());
        lines.append(who.isEmpty() ? why : QStringLiteral("%1: %2").arg(who, why));
    }
    return lines.join(QLatin1Char('\n'));
}

std::optional<QString> details::change(const QString &before, const QString &written, bool mayBeEmpty)
{
    const QString wanted = written.trimmed();
    return wanted == before.trimmed() || (wanted.isEmpty() && !mayBeEmpty) ? std::nullopt : std::optional(wanted);
}

void details::Line::tell(const QString &value)
{
    if (value == value_)
        return;
    value_ = value;
    kept_ = false;
}

ChatDetails::ChatDetails(Link *link, Accounts *accounts, ChatList *chats, Conversation *chat, ChatActs *acts, QObject *parent)
    : QObject(parent)
    , link_(link)
    , accounts_(accounts)
    , chats_(chats)
    , chat_(chat)
    , acts_(acts)
{
    connect(chat, &Conversation::chatChanged, this, &ChatDetails::renew);
    connect(chat, &Conversation::headerChanged, this, &ChatDetails::refresh);
    connect(chat, &Conversation::reloaded, this, [this] {
        // What the daemon told while it was out of reach was missed.
        if (open_)
            chat_->askDetails();
    });
    connect(chat, &Conversation::detailsFailed, this, [this](const QString &error) {
        // The page is short of what it is for.
        if (open_)
            Q_EMIT toast(daemonText(error));
    });
    connect(link, &Link::greeted, this, &ChatDetails::refresh);
}

bool ChatDetails::has(const QString &feature) const
{
    return link_->has(feature);
}

QJsonObject ChatDetails::account() const
{
    return accounts_->find(chat_->account());
}

bool ChatDetails::may(const char *what) const
{
    return chat_->isOpen() && details::may(account(), chat_->raw(), what, [this](const QString &feature) { return has(feature); });
}

bool ChatDetails::offered() const
{
    return chat_->isOpen() && details::offered(account(), [this](const QString &feature) { return has(feature); });
}

QString ChatDetails::connection() const
{
    return head::connection(chat_->raw(), accounts_->raw()).text;
}

QString ChatDetails::networkIcon() const
{
    const QString network = head::connection(chat_->raw(), accounts_->raw()).network;
    return network.isEmpty() ? QString() : networks::iconOf(network);
}

QString ChatDetails::about() const
{
    return rights::isDirect(chat_->raw()) ? topic_.value() : QString();
}

QString ChatDetails::address() const
{
    return chat_->details()["address"].toString().trimmed();
}

QString ChatDetails::presence() const
{
    return chat_->isOpen() ? head::presence(chat_->raw(), chat_->details()) : QString();
}

bool ChatDetails::muted() const
{
    return chat_->raw()["muted"].toBool();
}

QString ChatDetails::heading() const
{
    const qint64 count = chat_->details()["member_count"].toInteger();
    return count > 0 ? textCount("1 member", "{} members", count) : text("Members");
}

QString ChatDetails::note() const
{
    const std::optional<qint64> all = members::partly(members_.size(), chat_->details()["member_count"].toInteger());
    return all ? textWith2("Showing {} of {} members", QString::number(members_.size()), QString::number(*all)) : QString();
}

// Another chat is on screen, or the same one goes by another id.
void ChatDetails::renew()
{
    const bool same = chat_->is(key_);
    key_ = chat_->isOpen() ? chat_->key() : ChatKey();
    if (!same) {
        ++turn_;
        name_ = topic_ = {};
        members_.clear();
    }
    refresh();
}

void ChatDetails::refresh()
{
    if (!open_ || !chat_->isOpen()) {
        Q_EMIT changed();
        return;
    }
    const QJsonObject &chat = chat_->raw(), &known = chat_->details(), of = account();
    const auto has = [this](const QString &feature) { return this->has(feature); };
    name_.tell(chat_->name());
    topic_.tell(known["topic"].toString().trimmed());
    members_.show(known["members"].toArray(), [&](const QJsonObject &member) { return !members::acts(of, chat, member, has).isEmpty(); });
    QStringList shown;
    const QList<Section> all = details::sections(of, chat, known, has);
    for (const Section section : all)
        shown.append(details::name(section));
    const QVariantList danger = acts_->dangerOf(chat_->account(), chat_->chat());
    Q_EMIT changed();
    // What is made of these is made anew with them, so only when they are
    // others.
    if (std::exchange(sections_, shown) != shown)
        Q_EMIT sectionsChanged();
    if (std::exchange(danger_, danger) != danger)
        Q_EMIT dangerChanged();
}

void ChatDetails::open()
{
    open_ = true;
    members_.setQuery({});
    refresh();
}

void ChatDetails::ask()
{
    chat_->askDetails();
}

void ChatDetails::rename(const QString &written)
{
    if (renames())
        write(name_, written, false);
}

void ChatDetails::describe(const QString &written)
{
    if (describes())
        write(topic_, written, true);
}

// Has the daemon give the group another name, or another topic.
void ChatDetails::write(details::Line &line, const QString &written, bool topic)
{
    const std::optional<QString> wanted = line.busy() ? std::nullopt : details::change(line.shown(), written, topic);
    if (!wanted)
        return;
    line.ask(*wanted);
    Q_EMIT changed();
    const QJsonObject action = topic ? QJsonObject{{"do", "describe"}, {"text", *wanted}} : QJsonObject{{"do", "rename"}, {"name", *wanted}};
    const QJsonObject request{{"method", "administer"}, {"account", chat_->account()}, {"chat", chat_->chat()}, {"action", action}};
    link_->request(request, this, [this, &line, turn = turn_](const QJsonObject &, const QString &error) {
        if (!error.isEmpty()) {
            qCWarning(LOG) << "[details] changing a group:" << error;
            Q_EMIT toast(daemonText(error));
        }
        if (turn != turn_)
            return;
        line.settle(error.isEmpty());
        refresh();
        if (error.isEmpty())
            chat_->askDetails();
    });
}

std::optional<members::Act> ChatDetails::find(const QString &member, const QString &act) const
{
    const QJsonObject one = members_.find(member);
    if (one.isEmpty() || members_.isBusy(member))
        return {};
    const QList<members::Act> acts = members::acts(account(), chat_->raw(), one, [this](const QString &feature) { return has(feature); });
    const auto at = std::find_if(acts.begin(), acts.end(), [&act](members::Act other) { return members::name(other) == act; });
    return at == acts.end() ? std::nullopt : std::optional(*at);
}

QVariantList ChatDetails::actsOf(const QString &member) const
{
    QVariantList out;
    const QJsonObject one = members_.find(member);
    if (one.isEmpty() || members_.isBusy(member))
        return out;
    const QList<members::Act> acts = members::acts(account(), chat_->raw(), one, [this](const QString &feature) { return has(feature); });
    for (const members::Act act : acts)
        out.append(QVariantMap{{"name", members::name(act)}, {"text", members::label(act)}, {"icon", members::icon(act)}, {"danger", act == members::Act::Remove}});
    return out;
}

QVariantMap ChatDetails::questionOf(const QString &member, const QString &act) const
{
    if (find(member, act) != members::Act::Remove)
        return {};
    return {{"title", textWith("Remove {} from the group?", members_.find(member)["name"].toString())}, {"text", QString()}, {"action", text("Remove from the group")}};
}

void ChatDetails::run(const QString &account, const QString &chat, const QString &member, const QString &act)
{
    const std::optional<members::Act> what = chat_->is(account, chat) ? find(member, act) : std::nullopt;
    if (!what)
        return;
    const QJsonObject one = members_.find(member);
    const auto become = [&](const char *role) {
        administer(one, {{"do", "role"}, {"user", member}, {"role", role}, {"rights", QJsonValue()}, {"tag", QJsonValue()}, {"password", QJsonValue()}});
    };
    switch (*what) {
    case members::Act::Message:
        writeTo(one);
        break;
    case members::Act::MakeAdmin:
        become("admin");
        break;
    case members::Act::NoAdmin:
        become("member");
        break;
    case members::Act::Remove:
        administer(one, {{"do", "remove"}, {"users", QJsonArray{member}}, {"delete_messages", false}});
        break;
    }
}

// Has the daemon do something with a member. Their row says so until it
// answers.
void ChatDetails::administer(const QJsonObject &member, const QJsonObject &action)
{
    const QString id = member["id"].toString(), name = member["name"].toString();
    members_.setBusy(id, true);
    const QJsonObject request{{"method", "administer"}, {"account", chat_->account()}, {"chat", chat_->chat()}, {"action", action}};
    link_->request(request, this, [this, id, name, turn = turn_](const QJsonObject &answer, const QString &error) {
        if (!error.isEmpty())
            qCWarning(LOG) << "[details] changing a member:" << error;
        const QString refused = error.isEmpty() ? details::refusals(answer["result"].toObject(), [&name](const QString &) { return name; }) : daemonText(error);
        if (!refused.isEmpty())
            Q_EMIT toast(refused);
        if (turn != turn_)
            return;
        members_.setBusy(id, false);
        if (error.isEmpty())
            chat_->askDetails();
    });
}

// Opens the conversation with a member alone, which the daemon makes when there
// is none.
void ChatDetails::writeTo(const QJsonObject &member)
{
    const QString id = member["id"].toString();
    members_.setBusy(id, true);
    link_->request({{"method", "start_chat"}, {"account", chat_->account()}, {"contact", id}}, this,
        [this, id, turn = turn_](const QJsonObject &answer, const QString &error) {
            if (!error.isEmpty()) {
                qCWarning(LOG) << "[details] writing to a member:" << error;
                Q_EMIT toast(daemonText(error));
            }
            // The user is somewhere else.
            if (turn != turn_)
                return;
            members_.setBusy(id, false);
            const QJsonObject chat = answer["chat"].toObject();
            if (!open_ || !error.isEmpty() || chat.isEmpty())
                return;
            chats_->admit(chat);
            Q_EMIT begun(chat["account"].toString(), chat["id"].toString());
        });
}
