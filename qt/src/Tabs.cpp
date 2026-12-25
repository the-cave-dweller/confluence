// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#include "Tabs.h"

#include "Networks.h"
#include "Texts.h"

#include <QHash>
#include <QSet>
#include <algorithm>

namespace {

// The tab with every chat, as the settings call it.
const QString ALL = QStringLiteral("all");
// With a single network, the toggles are worth their room from this many chats
// on.
constexpr int ENOUGH = 15;

bool isGroup(const QJsonObject &chat)
{
    return chat["kind"].toString() == QLatin1String("group");
}

} // namespace

bool isUnread(const QJsonObject &chat)
{
    return chat["unread"].toInt() > 0 || chat["marked_unread"].toBool();
}

Choice Choice::remembered(const QVariantMap &settings)
{
    const QString tab = settings.value(QStringLiteral("tab")).toString();
    return {tab == ALL ? QString() : tab, settings.value(QStringLiteral("unread_only")).toBool(), settings.value(QStringLiteral("groups_only")).toBool(), {}};
}

QJsonObject Choice::changes(const Choice &before, const std::optional<Choice> &kept) const
{
    const auto news = [&](auto part) { return this->*part != before.*part || !kept || this->*part != (*kept).*part; };
    QJsonObject out;
    if (news(&Choice::tab))
        out["tab"] = tab.isEmpty() ? ALL : tab;
    if (news(&Choice::unread))
        out["unread_only"] = unread;
    if (news(&Choice::groups))
        out["groups_only"] = groups;
    return out;
}

bool Choice::isIn(const QJsonObject &chat, const QString &network) const
{
    return (tab.isEmpty() || tab == network) && (account.isEmpty() || account == chat["account"].toString());
}

bool Choice::shows(const QJsonObject &chat, const QString &network, bool stays) const
{
    return !chat["archived"].toBool() && isIn(chat, network) && (!unread || stays || isUnread(chat)) && (!groups || isGroup(chat));
}

bool Choice::archives(const QJsonObject &chat, const QString &network) const
{
    return chat["archived"].toBool() && isIn(chat, network);
}

Archived Choice::archived(const QList<QJsonObject> &chats, const std::function<QString(const QJsonObject &)> &networkOf) const
{
    Archived out;
    for (const QJsonObject &chat : chats)
        if (chat["archived"].toBool() && archives(chat, tab.isEmpty() ? QString() : networkOf(chat))) {
            ++out.chats;
            out.unread += isUnread(chat);
        }
    return out;
}

Choice Choice::revealing(const QJsonObject &chat, const QString &network, bool stays) const
{
    Choice out = *this;
    if (chat["archived"].toBool())
        return out;
    if (!tab.isEmpty() && tab != network) {
        out.tab.clear();
        out.account.clear();
    }
    if (out.account != chat["account"].toString())
        out.account.clear();
    out.unread = unread && (stays || isUnread(chat));
    out.groups = groups && isGroup(chat);
    return out;
}

QString Choice::nothing() const
{
    const QString name = networks::displayName(tab);
    if (tab.isEmpty())
        return !groups ? text("No unread chats") : unread ? text("No unread groups") : text("No groups");
    return !groups ? textWith("No unread chats in {}", name) : unread ? textWith("No unread groups in {}", name) : textWith("No groups in {}", name);
}

Overview Overview::of(const QJsonArray &accounts, const QList<QJsonObject> &chats)
{
    struct Linked {
        QString protocol;
        qsizetype place;
    };
    QHash<QString, Linked> linked;
    for (const QJsonValue &account : accounts)
        linked.insert(account["id"].toString(), {account["protocol"].toString(), linked.size()});

    Overview out;
    QSet<QString> archived;
    for (const QJsonObject &chat : chats) {
        const QString account = chat["account"].toString();
        const QString network = networks::of(linked.value(account).protocol, chat);
        if (chat["archived"].toBool()) {
            if (!network.isEmpty())
                archived.insert(network);
            continue;
        }
        const int counts = isUnread(chat) && !chat["muted"].toBool();
        ++out.chats;
        out.unread += counts;
        if (network.isEmpty())
            continue;
        auto tab = std::find_if(out.tabs.begin(), out.tabs.end(), [&network](const Tab &tab) { return tab.network == network; });
        if (tab == out.tabs.end())
            tab = out.tabs.insert(out.tabs.end(), {network, 0, {}});
        tab->unread += counts;
        if (!tab->accounts.contains(account))
            tab->accounts.append(account);
    }
    std::sort(out.tabs.begin(), out.tabs.end(), [](const Tab &a, const Tab &b) { return networks::before(a.network, b.network); });
    for (Tab &tab : out.tabs) {
        std::sort(tab.accounts.begin(), tab.accounts.end(), [&linked](const QString &a, const QString &b) { return linked[a].place < linked[b].place; });
        archived.remove(tab.network);
    }
    out.networks = int(out.tabs.size() + archived.size());
    return out;
}

bool Overview::hasToggles() const
{
    return hasTabs() || chats >= ENOUGH;
}

QStringList Overview::sharing(const QString &tab) const
{
    if (hasTabs())
        for (const Tab &one : tabs)
            if (one.network == tab && one.accounts.size() > 1)
                return one.accounts;
    return {};
}

Choice Overview::settle(Choice choice) const
{
    if (!hasTabs() || std::none_of(tabs.begin(), tabs.end(), [&choice](const Tab &tab) { return tab.network == choice.tab; }))
        choice.tab.clear();
    if (!sharing(choice.tab).contains(choice.account))
        choice.account.clear();
    choice.unread &= hasToggles();
    choice.groups &= hasToggles();
    return choice;
}

bool Overview::marks(const Choice &choice, bool searching) const
{
    if (searching)
        return networks > 1;
    return hasTabs() && (choice.tab.isEmpty() || !sharing(choice.tab).isEmpty());
}

std::optional<QString> Overview::at(int place) const
{
    if (place == 0)
        return QString();
    return place > 0 && place <= tabs.size() ? std::optional(tabs[place - 1].network) : std::nullopt;
}

QString Overview::beside(const QString &tab, bool forward) const
{
    int here = 0;
    for (int i = 0; i < tabs.size(); ++i)
        if (tabs[i].network == tab)
            here = i + 1;
    const int all = int(tabs.size()) + 1;
    return at((here + (forward ? 1 : all - 1)) % all).value_or(QString());
}

Trouble Trouble::of(const QJsonArray &accounts)
{
    const auto stateOf = [](const QJsonValue &account) { return account["state"]["state"].toString(); };
    const auto are = [&](const char *state) { return std::count_if(accounts.begin(), accounts.end(), [&](const QJsonValue &a) { return stateOf(a) == QLatin1String(state); }); };
    const auto offline = are("offline"), connecting = are("connecting");
    if (accounts.isEmpty())
        return {};
    if (offline == accounts.size())
        return {{}, text("Offline")};
    if (offline + connecting == accounts.size())
        return {{}, text("Connecting…")};
    QStringList names;
    for (const QJsonValue &value : accounts) {
        const QJsonObject account = value.toObject();
        if (stateOf(value) == QLatin1String("offline")) {
            // Two accounts of one network are told apart.
            const QString name = networks::accountName(account);
            const auto same = std::count_if(accounts.begin(), accounts.end(), [&name](const QJsonValue &a) { return networks::accountName(a.toObject()) == name; });
            names.append(same == 1 ? name : QStringLiteral("%1 (%2)").arg(name, account["label"].toString()));
        } else if (stateOf(value) == QLatin1String("online")) {
            QStringList down;
            const QJsonArray bridges = account["bridges"].toArray();
            for (const QJsonValue &bridge : bridges)
                if (const QString name = networks::displayName(bridge["network"].toString()); !bridge["connected"].toBool() && !down.contains(name))
                    down.append(name);
            // Its account is named once for all of them.
            if (!down.isEmpty())
                names.append(QStringLiteral("%1 (%2)").arg(down.join(QStringLiteral(", ")), networks::shortLabel(account, accounts)));
        }
    }
    return names.isEmpty() ? Trouble() : Trouble{names.join(QStringLiteral(" · ")), text("offline")};
}
