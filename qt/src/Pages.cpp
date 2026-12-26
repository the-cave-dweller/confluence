// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#include "Pages.h"

#include "Choices.h"
#include "Settings.h"
#include "Storage.h"
#include "Texts.h"

#include <algorithm>

namespace {

const QString GENERAL = QStringLiteral("general"), NOTIFICATIONS = QStringLiteral("notifications"), MEDIA = QStringLiteral("media"),
              STORAGE = QStringLiteral("storage"), PRIVACY = QStringLiteral("privacy"), APPEARANCE = QStringLiteral("appearance"),
              ACCOUNTS = QStringLiteral("accounts");
const QString LINK_PREVIEWS = QStringLiteral("privacy.link_previews"), ENTER_SENDS = QStringLiteral("composer.enter_sends");

using pages::Facts;
using pages::Line;

Line plain(const QString &row)
{
    return {row, {}, false};
}

// Waits for `reason` to be over, when there is one.
Line unless(const QString &row, const QString &reason)
{
    return {row, reason, !reason.isEmpty()};
}

bool isOn(const char *row, const QJsonObject &settings)
{
    return pages::value(QLatin1String(row), settings).toBool(true);
}

bool hasAccountOf(const char *protocol, const Facts &facts)
{
    return std::any_of(facts.accounts.begin(), facts.accounts.end(), [&](const QJsonValue &a) { return a["protocol"].toString() == QLatin1String(protocol); });
}

bool hasFailed(const QJsonObject &account)
{
    const QString state = account["state"]["state"].toString();
    return state == QLatin1String("needs_login") || state == QLatin1String("error");
}

// The switch of an account's notifications, on two pages.
Line notifies(const QString &account, const QJsonObject &settings)
{
    QString reason;
    if (!isOn("notifications.enabled", settings))
        reason = text("Message notifications are off");
    else if (!pages::connects(account, settings))
        reason = text("The account is paused");
    return unless(QStringLiteral("notifications.accounts.") + account, reason);
}

QList<Line> general(const Facts &facts)
{
    QList<Line> lines;
    if (facts.has("switches")) {
        const QString ends = isOn("service.background", facts.settings) ? QString() : text("Needs \"Stay connected with the window closed\"");
        lines = {plain(QStringLiteral("service.background")), unless(QStringLiteral("service.autostart"), ends)};
    }
    // This program sees to both by itself, and the daemon only keeps them.
    lines << unless(QStringLiteral("calls.camera"), facts.cameras == 0 ? text("No camera found") : QString()) << plain(ENTER_SENDS);
    return lines;
}

QList<Line> notifications(const Facts &facts)
{
    if (!facts.has("switches"))
        return {};
    const QString off = isOn("notifications.enabled", facts.settings) ? QString() : text("Message notifications are off");
    const QString ends = isOn("service.background", facts.settings) ? QString() : text("Only while the window is open");
    QList<Line> lines{{QStringLiteral("notifications.enabled"), ends, false}, unless(QStringLiteral("notifications.preview"), off),
        unless(QStringLiteral("notifications.sound"), off), unless(QStringLiteral("notifications.groups"), off), plain(QStringLiteral("notifications.calls"))};
    // With one account the switch of all of them does.
    if (facts.accounts.size() > 1)
        for (const QJsonValue &a : facts.accounts)
            lines.append(notifies(a["id"].toString(), facts.settings));
    return lines;
}

QList<Line> media(const Facts &facts)
{
    QList<Line> lines;
    for (const char *net : {"auto_download.unmetered", "auto_download.metered"}) {
        lines.append(plain(QLatin1String(net)));
        for (const char *part : {"images", "voice", "audio", "video", "files", "max_mb", "direct", "groups", "channels"})
            lines.append(plain(QStringLiteral("%1.%2").arg(QLatin1String(net), QLatin1String(part))));
    }
    lines << plain(QStringLiteral("playback.continue_next")) << plain(QStringLiteral("converter"));
    if (facts.has("switches"))
        lines.append(plain(QStringLiteral("stickers.import")));
    lines.append(plain(QStringLiteral("stickers.sync")));
    return lines;
}

QList<Line> storage(const Facts &facts)
{
    if (!facts.has("storage"))
        return {};
    const bool nothing = facts.usage && usage::clearable(*facts.usage).isEmpty();
    QList<Line> lines{plain(QStringLiteral("usage")), unless(QStringLiteral("clear"), nothing ? text("Nothing to clear") : QString())};
    for (const char *kept : {"images_days", "videos_days", "voice_days", "files_days", "include_sent", "max_mb"})
        lines.append(plain(QStringLiteral("storage.") + QLatin1String(kept)));
    if (facts.usage && !(*facts.usage)["chats"].toArray().isEmpty())
        lines.append(plain(QStringLiteral("conversations")));
    return lines;
}

QList<Line> privacy(const Facts &facts)
{
    // Its terms ask for these two of whoever connects with a program of
    // another maker.
    const bool telegram = hasAccountOf("telegram", facts);
    QList<Line> lines{{QStringLiteral("privacy.read_receipts"), telegram ? text("Telegram's terms ask apps to send them") : QString(), false},
        {QStringLiteral("privacy.typing"), telegram ? text("Telegram's terms ask apps to show it") : QString(), false}};
    if (facts.has("played"))
        lines.append(plain(QStringLiteral("privacy.played")));
    // The only network that tells it apart.
    if (facts.has("switches") && (facts.everyRow || hasAccountOf("whatsapp", facts)))
        lines.append(plain(QStringLiteral("privacy.online")));
    if (facts.has("link_previews"))
        lines.append(plain(LINK_PREVIEWS));
    return lines;
}

QList<Line> accounts(const Facts &facts)
{
    QList<Line> lines;
    for (const QJsonValue &a : facts.accounts) {
        lines.append(plain(QStringLiteral("account.") + a["id"].toString()));
        if (facts.has("switches"))
            lines.append(plain(QStringLiteral("accounts.connect.") + a["id"].toString()));
    }
    lines.append(plain(QStringLiteral("add-account")));
    return lines;
}

} // namespace

namespace pages {

const QStringList &ids()
{
    static const QStringList all{GENERAL, NOTIFICATIONS, MEDIA, STORAGE, PRIVACY, APPEARANCE, ACCOUNTS};
    return all;
}

QString title(const QString &page)
{
    if (page == GENERAL)
        return text("General");
    if (page == NOTIFICATIONS)
        return text("Notifications");
    if (page == MEDIA)
        return text("Media");
    if (page == STORAGE)
        return text("Storage");
    if (page == PRIVACY)
        return text("Privacy");
    if (page == APPEARANCE)
        return text("Appearance");
    return text("Accounts");
}

QString icon(const QString &page)
{
    if (page == GENERAL)
        return QStringLiteral("settings");
    if (page == NOTIFICATIONS)
        return QStringLiteral("bell");
    if (page == MEDIA)
        return QStringLiteral("download");
    if (page == STORAGE)
        return QStringLiteral("disk");
    if (page == PRIVACY)
        return QStringLiteral("lock");
    if (page == APPEARANCE)
        return QStringLiteral("brush");
    return QStringLiteral("person");
}

Sheet sheet(const QString &page, const Facts &facts)
{
    // This program keeps the look by itself.
    if (page == APPEARANCE)
        return {Sheet::Rows, {plain(QStringLiteral("look"))}};
    if (!facts.features)
        return {Sheet::Away};
    if (!facts.has("settings"))
        return {Sheet::Older};
    if (facts.settings.isEmpty())
        return {Sheet::Waiting};
    if (page == GENERAL)
        return {Sheet::Rows, general(facts)};
    if (page == NOTIFICATIONS)
        return {Sheet::Rows, notifications(facts)};
    if (page == MEDIA)
        return {Sheet::Rows, media(facts)};
    if (page == STORAGE)
        return {Sheet::Rows, storage(facts)};
    if (page == PRIVACY)
        return {Sheet::Rows, privacy(facts)};
    if (page == ACCOUNTS)
        return {Sheet::Rows, accounts(facts)};
    return {};
}

QStringList offered(const Facts &facts)
{
    QStringList out;
    for (const QString &page : ids())
        if (sheet(page, facts) != Sheet{})
            out.append(page);
    return out;
}

QList<Line> account(const QString &id, const Facts &facts)
{
    const auto found = std::find_if(facts.accounts.begin(), facts.accounts.end(), [&](const QJsonValue &a) { return a["id"].toString() == id; });
    if (found == facts.accounts.end() || facts.settings.isEmpty())
        return {};
    const QJsonObject account = found->toObject();
    const bool switches = facts.has("switches");
    QList<Line> lines;
    if (hasFailed(account))
        lines.append(plain(QStringLiteral("relink")));
    if (!account["bridges"].toArray().isEmpty())
        lines.append(plain(QStringLiteral("networks")));
    if (switches)
        lines.append(unless(QStringLiteral("reconnect"), connects(id, facts.settings) ? QString() : text("The account is paused")));
    if (account["needs_verification"].toBool())
        lines.append(plain(QStringLiteral("unlock")));
    if (switches)
        lines.append(notifies(id, facts.settings));
    lines.append(plain(QStringLiteral("remove")));
    return lines;
}

QJsonValue value(const QString &row, const QJsonObject &settings)
{
    QJsonValue at = settings;
    const QStringList path = Settings::parts(row);
    for (const QString &key : path)
        at = at[key];
    if (!at.isUndefined() && !at.isNull())
        return at;
    // The first is no switch, and the other the only one that is off until the
    // user turns it on.
    return row == ENTER_SENDS ? QJsonValue(QStringLiteral("auto")) : QJsonValue(row != LINK_PREVIEWS);
}

bool connects(const QString &account, const QJsonObject &settings)
{
    return value(QStringLiteral("accounts.connect.") + account, settings).toBool(true);
}

QString summary(const QString &page, const Facts &facts)
{
    if (facts.settings.isEmpty() || sheet(page, facts).standing != Sheet::Rows)
        return {};
    if (page == NOTIFICATIONS) {
        if (!isOn("notifications.enabled", facts.settings))
            return text("Off");
        return isOn("service.background", facts.settings) ? text("On") : text("Only while the window is open");
    }
    if (page == MEDIA) {
        const QJsonObject rules = facts.settings["auto_download"].toObject();
        return textWith2("Wi-Fi: {} · mobile data: {}", kinds(rules["unmetered"].toObject()).toLower(), kinds(rules["metered"].toObject()).toLower());
    }
    if (page == STORAGE)
        return facts.usage ? usage::taken(*facts.usage) : QString();
    if (page == ACCOUNTS)
        return accountsSummary(facts.accounts);
    return {};
}

QString accountsSummary(const QJsonArray &accounts)
{
    if (accounts.isEmpty())
        return text("No accounts yet");
    const QString all = textCount("1 account", "{} accounts", accounts.size());
    const auto some = std::count_if(accounts.begin(), accounts.end(), [](const QJsonValue &a) { return a["needs_verification"].toBool() || hasFailed(a.toObject()); });
    return some == 0 ? all : QStringLiteral("%1 · %2").arg(all, textCount("1 needs attention", "{} need attention", some));
}

QString kinds(const QJsonObject &rule)
{
    QStringList on;
    const auto add = [&](const char *kind, const QString &name) {
        // Only the first one begins a sentence.
        if (rule[QLatin1String(kind)].toBool())
            on.append(on.isEmpty() ? name : name.toLower());
    };
    add("images", text("Pictures"));
    add("voice", text("Voice messages"));
    add("audio", text("Audio"));
    add("video", text("Videos"));
    add("files", text("Files"));
    return on.isEmpty() ? text("Nothing") : on.join(QStringLiteral(", "));
}

QString ruleSummary(const QJsonObject &rule)
{
    const int most = rule["max_mb"].toInt();
    const bool none = kinds(rule) == text("Nothing");
    return none || most == 0 ? kinds(rule) : QStringLiteral("%1 · %2").arg(kinds(rule), textWith("up to {}", choices::sizeName(most)));
}

} // namespace pages
