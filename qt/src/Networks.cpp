// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#include "Networks.h"

#include "Texts.h"

#include <QHash>
#include <algorithm>

namespace {

struct Network {
    const char *id, *name, *color;
};

// Those with an icon of their own, `confluence-ID-symbolic`, in the order of
// their tabs. It is a copy of the table of the daemon, `network.rs` of the
// core, and so are the names below that bridges give them: every build
// compares them (tools/networks.py).
constexpr Network NETWORKS[] = {
    {"whatsapp", "WhatsApp", "#26a269"},
    {"telegram", "Telegram", "#3584e4"},
    {"matrix", "Matrix", "#3d3846"},
    {"bluesky", "Bluesky", "#1c71d8"},
    {"discord", "Discord", "#613583"},
    {"googlechat", "Google Chat", "#1b7a4f"},
    {"gmessages", "Google Messages", "#1a5fb4"},
    {"gvoice", "Google Voice", "#0f6e7c"},
    {"groupme", "GroupMe", "#0b7a9c"},
    {"imessage", "iMessage", "#2a8f45"},
    {"instagram", "Instagram", "#b5154f"},
    {"irc", "IRC", "#5e5c64"},
    {"line", "LINE", "#3a853a"},
    {"linkedin", "LinkedIn", "#15539e"},
    {"facebook", "Messenger", "#813d9c"},
    {"signal", "Signal", "#2a62c9"},
    {"slack", "Slack", "#8f5400"},
    {"sms", "SMS", "#63452c"},
    {"twitter", "X", "#241f31"},
    {"zulip", "Zulip", "#a51d2d"},
};
constexpr const char *GENERIC_ICON = "confluence-chat-symbolic";
constexpr const char *GENERIC_COLOR = "#5e5c64";
// Matrix accounts on the server of Beeper have an icon and a colour of their
// own.
constexpr const char *BEEPER = "beeper";
constexpr const char *BEEPER_COLOR = "#9141ac";

struct Spelling {
    const char *reported, *id;
};
constexpr Spelling SPELLINGS[] = {
    {"facebookgo", "facebook"},
    {"mautrix-whatsapp", "whatsapp"},
    {"whatsappcloud", "whatsapp"},
    {"whatsappgo", "whatsapp"},
    {"instagramgo", "instagram"},
    {"slackgo", "slack"},
    {"discordgo", "discord"},
    {"imessagego", "imessage"},
    {"imessagecloud", "imessage"},
    {"imessage-sms", "imessage"},
    {"imessage-ios", "imessage"},
    {"imessage-nosip", "imessage"},
    {"imessagego-sms", "imessage"},
    {"gmessages-sms", "gmessages"},
    {"gmessages-rcs", "gmessages"},
    {"android-sms", "sms"},
};

// Its place in the table; the end of it for one that is not there.
int placeOf(const QString &id)
{
    static const QHash<QString, int> places = [] {
        QHash<QString, int> out;
        for (const Network &network : NETWORKS)
            out.insert(QString::fromLatin1(network.id), int(out.size()));
        return out;
    }();
    return places.value(id, int(std::size(NETWORKS)));
}

const Network *known(const QString &id)
{
    const int place = placeOf(id);
    return place < int(std::size(NETWORKS)) ? &NETWORKS[place] : nullptr;
}

bool isBeeper(const QJsonObject &account)
{
    return account["protocol"].toString() == QLatin1String("matrix") && account["label"].toString().endsWith(QLatin1String(":beeper.com"), Qt::CaseInsensitive);
}

} // namespace

namespace networks {

QString name(const QString &protocol)
{
    if (protocol == QLatin1String("demo"))
        return text("Demo");
    return known(protocol) ? displayName(protocol) : protocol;
}

QString nameFor(const QString &protocol, const QJsonArray &accounts)
{
    for (const QJsonValue &a : accounts)
        if (a["protocol"].toString() == protocol && isBeeper(a.toObject()))
            return text("Beeper");
    return name(protocol);
}

QString icon(const QString &protocol)
{
    if (protocol == QLatin1String("demo"))
        return QStringLiteral("flask");
    return QStringLiteral("confluence-%1-symbolic").arg(protocol);
}

QStringList linked(const QJsonArray &accounts)
{
    QStringList out;
    for (const QJsonValue &a : accounts)
        if (const QString protocol = a["protocol"].toString(); !out.contains(protocol))
            out.append(protocol);
    return out;
}

bool isNative(const QJsonObject &account)
{
    return account["id"].toString() == QLatin1String("whatsapp-native");
}

bool hasNative(const QJsonArray &accounts)
{
    return std::any_of(accounts.begin(), accounts.end(), [](const QJsonValue &a) { return isNative(a.toObject()); });
}

QStringList forStickers(const QJsonArray &accounts)
{
    QJsonArray some;
    for (const QJsonValue &a : accounts)
        if (!isNative(a.toObject()))
            some.append(a);
    return linked(some);
}

bool uses(const QJsonObject &account, const QJsonObject &settings)
{
    if (account["protocol"].toString() != QLatin1String("whatsapp"))
        return true;
    const QJsonObject chosen = settings["accounts"].toObject();
    if (isNative(account))
        return chosen["whatsapp"].toString() == QLatin1String("arton") && chosen["whatsapp_chats"].toBool();
    return chosen["whatsapp"].toString() == QLatin1String("bridge");
}

QString accountName(const QJsonObject &account)
{
    return isBeeper(account) ? text("Beeper") : name(account["protocol"].toString());
}

QString signInPage(const QJsonObject &account)
{
    const QString protocol = account["protocol"].toString();
    return isBeeper(account) ? QStringLiteral("beeper") : known(protocol) ? protocol : QString();
}

QString shortLabel(const QJsonObject &account, const QJsonArray &accounts)
{
    const auto beepers = std::count_if(accounts.begin(), accounts.end(), [](const QJsonValue &a) { return isBeeper(a.toObject()); });
    return isBeeper(account) && beepers <= 1 ? text("Beeper") : account["label"].toString();
}

QString shortName(const QJsonObject &account, const QJsonArray &accounts)
{
    const QString name = accountName(account);
    const auto same = std::count_if(accounts.begin(), accounts.end(), [&name](const QJsonValue &a) { return accountName(a.toObject()) == name; });
    return same <= 1 ? name : account["label"].toString();
}

QString normalize(const QString &id)
{
    static const QHash<QString, QString> same = [] {
        QHash<QString, QString> out;
        for (const Spelling &spelling : SPELLINGS)
            out.insert(QString::fromLatin1(spelling.reported), QString::fromLatin1(spelling.id));
        return out;
    }();
    QString out = id.trimmed().toLower();
    if (out.startsWith(QLatin1String("sh-")))
        out.remove(0, 3);
    return same.value(out, out);
}

QString of(const QString &protocol, const QJsonObject &chat)
{
    if (protocol.isEmpty() || protocol == QLatin1String("whatsapp") || protocol == QLatin1String("telegram"))
        return protocol;
    const QString network = normalize(chat["network"].toString());
    return network.isEmpty() ? QStringLiteral("matrix") : network;
}

bool isBridged(const QString &protocol, const QJsonObject &chat)
{
    return of(protocol, chat) != of(protocol, {});
}

QString displayName(const QString &network)
{
    const Network *entry = known(network);
    return entry ? QString::fromUtf8(entry->name) : network.left(1).toUpper() + network.mid(1);
}

bool isName(const QString &word)
{
    return std::any_of(std::begin(NETWORKS), std::end(NETWORKS), [&word](const Network &network) { return word == QLatin1String(network.name); });
}

QString iconOf(const QString &network)
{
    return known(network) || network == QLatin1String(BEEPER) ? QStringLiteral("confluence-%1-symbolic").arg(network) : QString::fromLatin1(GENERIC_ICON);
}

QString colorOf(const QString &network)
{
    const Network *entry = known(network);
    return QString::fromLatin1(entry ? entry->color : network == QLatin1String(BEEPER) ? BEEPER_COLOR : GENERIC_COLOR);
}

bool before(const QString &a, const QString &b)
{
    const int x = placeOf(a), y = placeOf(b);
    return x != y ? x < y : a < b;
}

} // namespace networks
