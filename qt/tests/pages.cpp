// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#include "Pages.h"
#include "Tests.h"
#include "Texts.h"

using namespace pages;

// Which pages and rows the settings have.
class PagesTest : public QObject
{
    Q_OBJECT
    static QJsonObject account(const char *id, const char *protocol, const char *state = "online") { return {{"id", id}, {"protocol", protocol}, {"label", id}, {"state", QJsonObject{{"state", state}}}}; }
    static QJsonObject set(const char *group, const QJsonObject &values) { return {{group, values}}; }
    // A daemon that can do it all, with one account of the demonstration.
    static Facts all(const QJsonObject &settings = set("playback", {{"speed", 100}}))
    {
        return {QStringList{"settings", "switches", "storage", "played"}, settings, QJsonArray{account("demo-1", "demo")}, std::nullopt, false, std::nullopt};
    }
    static QStringList names(const QList<Line> &lines)
    {
        QStringList out;
        for (const Line &line : lines)
            out.append(line.row);
        return out;
    }
    static QStringList rows(const char *page, const Facts &facts) { return names(sheet(page, facts).lines); }
    static Line row(const char *page, const char *name, const Facts &facts)
    {
        for (const Line &line : sheet(page, facts).lines)
            if (line.row == QLatin1String(name))
                return line;
        return {};
    }

private Q_SLOTS:
    void aPageHasAnId()
    {
        QCOMPARE(ids(), QStringList({"general", "notifications", "media", "storage", "privacy", "appearance", "accounts"}));
        QStringList titles, icons;
        for (const QString &id : ids()) {
            titles.append(title(id));
            icons.append(icon(id));
        }
        QCOMPARE(icons.removeDuplicates(), 0);
        QCOMPARE(titles, QStringList({text("General"), text("Notifications"), text("Media"), text("Storage"), text("Privacy"), text("Appearance"), text("Accounts")}));
        QCOMPARE(sheet("kitchen", all()), Sheet{});
    }

    void aServiceWithoutSettingsGetsOnlyThePageAboutIt()
    {
        Facts facts = all();
        facts.features = QStringList{"transfers"};
        for (const QString &page : ids())
            QCOMPARE(sheet(page, facts).standing, page == "appearance" ? Sheet::Rows : Sheet::Older);
        QCOMPARE(offered(facts), ids());
        QCOMPARE(summary("notifications", facts), "");
        facts.features.reset();
        QCOMPARE(sheet("media", facts).standing, Sheet::Away);
        QCOMPARE(rows("appearance", facts), QStringList("look"));
        // It has not told them yet.
        facts = all({});
        QCOMPARE(sheet("media", facts).standing, Sheet::Waiting);
        QCOMPARE(summary("accounts", facts), "");
    }

    void aServiceWithoutSwitchesHasNoneOfTheirRows()
    {
        Facts facts = all();
        facts.features = QStringList{"settings", "storage"};
        facts.accounts = {account("a", "whatsapp"), account("b", "telegram")};
        QCOMPARE(offered(facts), QStringList({"general", "media", "storage", "privacy", "appearance", "accounts"}));
        QCOMPARE(rows("general", facts), QStringList({"calls.camera", "composer.enter_sends"}));
        QVERIFY(!rows("media", facts).contains("stickers.import"));
        QVERIFY(rows("media", facts).contains("stickers.sync"));
        QCOMPARE(rows("privacy", facts), QStringList({"privacy.read_receipts", "privacy.typing"}));
        QCOMPARE(rows("accounts", facts), QStringList({"account.a", "account.b", "add-account"}));
        QCOMPARE(names(pages::account("a", facts)), QStringList("remove"));
        facts.features = QStringList{"settings", "switches"};
        QVERIFY(!offered(facts).contains("storage"));
    }

    void everyPageHasItsRowsInOrder()
    {
        const Facts facts = all();
        QCOMPARE(offered(facts), ids());
        QCOMPARE(rows("general", facts), QStringList({"service.background", "service.autostart", "calls.camera", "composer.enter_sends"}));
        QCOMPARE(rows("notifications", facts), QStringList({"notifications.enabled", "notifications.preview", "notifications.sound", "notifications.groups", "notifications.calls"}));
        QStringList media;
        for (const char *net : {"unmetered", "metered"}) {
            media.append(QStringLiteral("auto_download.") + net);
            for (const char *part : {"images", "voice", "audio", "video", "files", "max_mb", "direct", "groups", "channels"})
                media.append(QStringLiteral("auto_download.%1.%2").arg(net, part));
        }
        QCOMPARE(rows("media", facts), media + QStringList({"playback.continue_next", "converter", "stickers.import", "stickers.sync"}));
        QCOMPARE(rows("storage", facts), QStringList({"usage", "clear", "storage.images_days", "storage.videos_days", "storage.voice_days", "storage.files_days", "storage.include_sent", "storage.max_mb"}));
        QCOMPARE(rows("privacy", facts), QStringList({"privacy.read_receipts", "privacy.typing", "privacy.played"}));
        QCOMPARE(rows("accounts", facts), QStringList({"account.demo-1", "accounts.connect.demo-1", "add-account"}));
        QCOMPARE(names(pages::account("demo-1", facts)), QStringList({"reconnect", "notifications.accounts.demo-1", "remove"}));
        QCOMPARE(pages::account("nobody", facts), QList<Line>());
    }

    void whatWaitsForAnotherRowIsGreyedAndSaysSo()
    {
        const Facts off = all(set("notifications", {{"enabled", false}, {"calls", true}}));
        for (const char *name : {"notifications.preview", "notifications.sound", "notifications.groups"})
            QCOMPARE(row("notifications", name, off), (Line{name, text("Message notifications are off"), true}));
        QVERIFY(!row("notifications", "notifications.enabled", off).greyed);
        QVERIFY(!row("notifications", "notifications.calls", off).greyed);

        const Facts closed = all(set("service", {{"background", false}}));
        QCOMPARE(row("general", "service.autostart", closed), (Line{"service.autostart", text("Needs \"Stay connected with the window closed\""), true}));
        QCOMPARE(row("general", "service.background", closed), (Line{"service.background", {}, false}));
        // Not before the cameras were looked for.
        Facts looked = all();
        QCOMPARE(row("general", "calls.camera", looked), (Line{"calls.camera", {}, false}));
        looked.cameras = 0;
        QCOMPARE(row("general", "calls.camera", looked), (Line{"calls.camera", text("No camera found"), true}));
        looked.cameras = 1;
        QCOMPARE(row("general", "calls.camera", looked), (Line{"calls.camera", {}, false}));
        // It still works while there is a window.
        QCOMPARE(row("notifications", "notifications.enabled", closed), (Line{"notifications.enabled", text("Only while the window is open"), false}));
        QVERIFY(!row("notifications", "notifications.preview", closed).greyed);

        const Facts paused = all(set("accounts", {{"connect", QJsonObject{{"demo-1", false}}}}));
        const QList<Line> its = pages::account("demo-1", paused);
        QCOMPARE(its[0], (Line{"reconnect", text("The account is paused"), true}));
        QCOMPARE(its[1], (Line{"notifications.accounts.demo-1", text("The account is paused"), true}));
        QCOMPARE(its[2], (Line{"remove", {}, false}));
    }

    void aNetworkBringsItsRowsAndLines()
    {
        Facts facts = all();
        QVERIFY(!rows("privacy", facts).contains("privacy.online"));
        QCOMPARE(row("privacy", "privacy.typing", facts).note, "");
        facts.everyRow = true;
        QVERIFY(rows("privacy", facts).contains("privacy.online"));
        QCOMPARE(row("privacy", "privacy.typing", facts).note, "");
        facts.everyRow = false;
        facts.accounts = {account("w", "whatsapp"), account("t", "telegram")};
        QVERIFY(rows("privacy", facts).contains("privacy.online"));
        QCOMPARE(row("privacy", "privacy.read_receipts", facts), (Line{"privacy.read_receipts", text("Telegram's terms ask apps to send them"), false}));
        QCOMPARE(row("privacy", "privacy.typing", facts), (Line{"privacy.typing", text("Telegram's terms ask apps to show it"), false}));
        QCOMPARE(row("privacy", "privacy.played", facts).note, "");
        // With two of them each has a switch for its notifications.
        QCOMPARE(rows("notifications", facts).mid(5), QStringList({"notifications.accounts.w", "notifications.accounts.t"}));
    }

    // The site learns of it: nobody is told anything before the user says so.
    void whatEnterDoesIsKnownBeforeItIsChosen()
    {
        QCOMPARE(pages::value("composer.enter_sends", {}), QJsonValue("auto"));
        QCOMPARE(pages::value("composer.enter_sends", QJsonObject{{"composer", QJsonObject{{"enter_sends", "off"}}}}), QJsonValue("off"));
    }

    void linksArePreviewedOnlyWhenTheUserSaysSo()
    {
        Facts facts = all();
        QVERIFY(!rows("privacy", facts).contains("privacy.link_previews"));
        facts.features->append("link_previews");
        QCOMPARE(rows("privacy", facts).last(), "privacy.link_previews");
        QCOMPARE(pages::value("privacy.link_previews", {}), QJsonValue(false));
        QCOMPARE(pages::value("privacy.typing", {}), QJsonValue(true));
        QCOMPARE(pages::value("privacy.link_previews", QJsonObject{{"privacy", QJsonObject{{"link_previews", true}}}}), QJsonValue(true));
    }

    void anAccountOffersWhatHelpsIt()
    {
        Facts facts = all();
        QJsonObject beeper = account("b", "matrix", "needs_login");
        beeper["bridges"] = QJsonArray{QJsonObject{{"network", "whatsapp"}, {"connected", true}}};
        beeper["needs_verification"] = true;
        facts.accounts = {beeper, account("e", "telegram", "error"), account("c", "telegram", "connecting")};
        QCOMPARE(names(pages::account("b", facts)), QStringList({"relink", "networks", "reconnect", "unlock", "notifications.accounts.b", "remove"}));
        QCOMPARE(names(pages::account("e", facts)), QStringList({"relink", "reconnect", "notifications.accounts.e", "remove"}));
        QCOMPARE(names(pages::account("c", facts)), QStringList({"reconnect", "notifications.accounts.c", "remove"}));
    }

    void storageSaysWhenThereIsNothingToClear()
    {
        Facts facts = all();
        QVERIFY(!row("storage", "clear", facts).greyed);
        const auto item = [](const char *kind, int files, bool clearable) { return QJsonObject{{"class", kind}, {"files", files}, {"bytes", files * 1000}, {"clearable", clearable}}; };
        facts.usage = QJsonObject{{"items", QJsonArray{item("images", 0, true), item("history", 1, false)}}, {"chats", QJsonArray()}};
        QCOMPARE(row("storage", "clear", facts), (Line{"clear", text("Nothing to clear"), true}));
        QVERIFY(!rows("storage", facts).contains("conversations"));
        facts.usage = QJsonObject{{"items", QJsonArray{item("images", 2, true)}}, {"chats", QJsonArray{QJsonObject{{"account", "a"}, {"chat", "c"}}}}};
        QCOMPARE(row("storage", "clear", facts), (Line{"clear", {}, false}));
        QCOMPARE(rows("storage", facts).last(), "conversations");
    }

    void everyRowThatIsASettingFindsIt()
    {
        const QJsonObject settings{{"notifications", QJsonObject{{"enabled", false}, {"groups", "mentions"}, {"accounts", QJsonObject{{"a.b", false}}}}},
            {"auto_download", QJsonObject{{"metered", QJsonObject{{"max_mb", 2}, {"images", true}}}}}};
        QCOMPARE(value("notifications.enabled", settings), false);
        QCOMPARE(value("notifications.groups", settings), "mentions");
        QCOMPARE(value("notifications.accounts.a.b", settings), false);
        QCOMPARE(value("auto_download.metered.max_mb", settings), 2);
        QVERIFY(value("auto_download.metered", settings).isObject());
        // Nobody touched it.
        QCOMPARE(value("notifications.accounts.other", settings), true);
        QVERIFY(connects("other", settings));
    }

    void theIndexTellsBothConnections()
    {
        const QJsonObject wifi{{"images", true}, {"voice", true}, {"files", false}, {"max_mb", 25}}, mobile{{"images", false}, {"max_mb", 2}};
        const Facts facts = all(set("auto_download", {{"unmetered", wifi}, {"metered", mobile}}));
        QCOMPARE(summary("media", facts), textWith2("Wi-Fi: {} · mobile data: {}", QStringLiteral("%1, %2").arg(text("Pictures"), text("Voice messages")).toLower(), text("Nothing").toLower()));
    }

    void ruleSummaryListsWhatIsOn()
    {
        QCOMPARE(kinds({{"images", true}, {"voice", true}, {"video", true}}), QStringLiteral("%1, %2, %3").arg(text("Pictures"), text("Voice messages").toLower(), text("Videos").toLower()));
        QCOMPARE(kinds({}), text("Nothing"));
        QCOMPARE(ruleSummary({{"images", true}, {"max_mb", 25}}), text("Pictures") + " · " + textWith("up to {}", "25 MB"));
        QCOMPARE(ruleSummary({{"images", true}, {"max_mb", 0}}), text("Pictures"));
        // With nothing on, the size says nothing.
        QCOMPARE(ruleSummary({{"max_mb", 25}}), text("Nothing"));
    }

    void theIndexSumsUpWhatIsSet()
    {
        QCOMPARE(summary("notifications", all()), text("On"));
        QCOMPARE(summary("notifications", all(set("notifications", {{"enabled", false}}))), text("Off"));
        QCOMPARE(summary("notifications", all(set("service", {{"background", false}}))), text("Only while the window is open"));
        QCOMPARE(summary("general", all()), "");
        QCOMPARE(summary("storage", all()), "");
        Facts facts = all();
        facts.usage = QJsonObject{{"items", QJsonArray{QJsonObject{{"bytes", 1'500'000}}, QJsonObject{{"bytes", 500'000}}}}};
        QVERIFY(summary("storage", facts).startsWith('2'));
        // Not without the switches: there is no page.
        facts.features = QStringList{"settings"};
        QCOMPARE(sheet("notifications", facts), Sheet{});
    }

    void theIndexCountsThoseThatNeedSomething()
    {
        QCOMPARE(accountsSummary({}), text("No accounts yet"));
        QCOMPARE(accountsSummary({account("a", "demo")}), textCount("1 account", "{} accounts", 1));
        QJsonObject locked = account("b", "matrix");
        locked["needs_verification"] = true;
        QCOMPARE(accountsSummary({account("a", "demo", "offline"), locked}), textCount("1 account", "{} accounts", 2) + " · " + textCount("1 needs attention", "{} need attention", 1));
        QCOMPARE(accountsSummary({account("a", "demo", "error"), locked, account("c", "demo", "needs_login")}), textCount("1 account", "{} accounts", 3) + " · " + textCount("1 needs attention", "{} need attention", 3));
    }
};

CONFLUENCE_TEST(PagesTest, "pages")
#include "pages.moc"
