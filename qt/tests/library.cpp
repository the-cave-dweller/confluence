// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#include "StickerView.h"

#include "Accounts.h"
#include "Link.h"
#include "Networks.h"
#include "Peer.h"
#include "Settings.h"
#include "Tests.h"
#include "Texts.h"

#include <QSignalSpy>

// The sticker library: what is asked of the networks, and what is shown.
class LibraryTest : public QObject
{
    Q_OBJECT
    std::unique_ptr<Peer> peer_;
    std::unique_ptr<Link> link_;
    std::unique_ptr<Accounts> accounts_;
    std::unique_ptr<Settings> settings_;
    std::unique_ptr<Library> library_;
    QStringList toasts_;
    QJsonArray stickers_, packs_, folders_;
    QObject looker_;
    // Replies that stand in for the usual ones, by method.
    QHash<QString, QJsonObject> instead_;

    static QJsonObject account(const char *protocol, const char *state, const char *id = "a") { return {{"id", id}, {"label", id}, {"protocol", protocol}, {"state", QJsonObject{{"state", state}}}}; }
    static QJsonObject sticker(const char *id, const QJsonArray &networks) { return {{"id", id}, {"path", QStringLiteral("/stickers/%1.webp").arg(QLatin1String(id))}, {"networks", networks}}; }
    static QJsonObject of(const char *pack, int position, QJsonObject sticker)
    {
        sticker["pack"] = QString(pack).toUpper();
        sticker["pack_id"] = pack;
        sticker["position"] = position;
        return sticker;
    }
    // On Telegram, where it is from, and with this state on WhatsApp.
    static QJsonObject pack(const char *id, int have, int count, const char *copy = "absent", const char *folder = "installed")
    {
        const auto on = [&](const char *network, const char *state) { return QJsonObject{{"network", network}, {"state", state}, {"count", count}, {"reason", "It is full"}}; };
        return {{"id", id}, {"title", QString(id).toUpper()}, {"origin", "telegram"}, {"folder", folder}, {"kind", "stickers"}, {"count", count}, {"have", have},
            {"on", QJsonArray{on("telegram", "native"), on("whatsapp", copy)}}};
    }
    static QJsonObject status(bool enabled, bool running, int copied, int pending, bool removing = false)
    {
        return {{"enabled", enabled}, {"running", running}, {"copied", copied}, {"pending", QJsonArray{QJsonObject{{"network", "telegram"}, {"count", pending}}}}, {"failed", 0}, {"removing", removing}, {"asked", 0}};
    }
    // The daemon knows packs, and is asked for them again.
    void knowPacks()
    {
        peer_->hello["features"] = QJsonArray{"transfers", "settings", "storage", "packs"};
        QSignalSpy greeted(link_.get(), &Link::greeted);
        peer_->drop();
        QVERIFY(greeted.wait(3000));
        accounts_->replace({account("telegram", "online"), account("whatsapp", "online", "b")});
    }
    // As the panel on a phone does it.
    static void see(StickerView &view)
    {
        view.setSide(80);
        view.setWidth(320);
        view.setHeight(200);
        view.setLooked(true);
    }
    static QStringList tabs(const StickerView &view)
    {
        QStringList out;
        for (const Rows::Row &row : view.strip()->rows())
            out.append(row.key);
        return out;
    }
    void load(const QJsonArray &stickers)
    {
        stickers_ = stickers;
        QSignalSpy changed(library_.get(), &Library::changed);
        library_->look(&looker_, true);
        peer_->say({{"event", "stickers"}});
        QVERIFY(changed.wait());
        QTRY_COMPARE(library_->all().size(), stickers.size());
    }
    void report(const QJsonObject &status)
    {
        QSignalSpy changed(library_.get(), &Library::syncChanged);
        peer_->say({{"event", "sticker_sync"}, {"status", status}});
        QVERIFY(changed.wait());
    }
    QStringList askedFor(const char *method) const
    {
        QStringList out;
        for (const QJsonObject &request : peer_->asked(method))
            out.append(request["sticker"].toString());
        return out;
    }

private Q_SLOTS:
    void init()
    {
        toasts_.clear();
        instead_.clear();
        stickers_ = packs_ = folders_ = {};
        peer_ = std::make_unique<Peer>();
        peer_->answer = [this](const QString &method, const QJsonObject &) -> QJsonObject {
            if (instead_.contains(method))
                return instead_[method];
            if (method == "list_stickers")
                return {{"reply", "stickers"}, {"stickers", stickers_}};
            if (method == "list_sticker_packs" || method == "set_pack_network" || method == "edit_sticker_folder")
                return {{"reply", "sticker_packs"}, {"packs", packs_}, {"folders", folders_}, {"next", QJsonValue::Null}};
            if (method == "fetch_pack")
                return {};
            if (method.contains("sticker_sync"))
                return {{"reply", "sticker_sync"}, {"status", status(false, false, 0, 0)}};
            return {{"reply", "ok"}};
        };
        link_ = std::make_unique<Link>();
        accounts_ = std::make_unique<Accounts>(link_.get());
        settings_ = std::make_unique<Settings>(link_.get());
        library_ = std::make_unique<Library>(link_.get(), accounts_.get(), settings_.get());
        StickerView::setLibrary(library_.get());
        connect(library_.get(), &Library::toast, this, [this](const QString &text) { toasts_.append(text); });
        QSignalSpy greeted(link_.get(), &Link::greeted);
        link_->start();
        QVERIFY(greeted.wait());
    }

    void cleanup()
    {
        StickerView::setLibrary(nullptr);
        library_.reset();
        settings_.reset();
        accounts_.reset();
        link_.reset();
        peer_.reset();
    }

    // The one a network already holds is the user's own there.
    void aStickerAlreadyInTheNetworkIsNotAddedAgain()
    {
        accounts_->replace({account("telegram", "online")});
        load({sticker("native", {"telegram"}), sticker("elsewhere", {"whatsapp"}), sticker("imported", {}), sticker("unpicked", {})});
        QVERIFY(library_->addTo({"native", "elsewhere", "imported", "gone"}, "telegram"));
        QTRY_COMPARE(askedFor("file_sticker"), (QStringList{"elsewhere", "imported"}));
        const QJsonObject request = peer_->asked("file_sticker").first();
        QCOMPARE(request["network"], "telegram");
        QCOMPARE(request["favorite"].toBool(true), false);
        // Nothing left to ask is no failure.
        peer_->forget();
        QVERIFY(!library_->addTo({"native"}, "telegram"));
        QTest::qWait(30);
        QCOMPARE(askedFor("file_sticker"), QStringList{});
        QCOMPARE(toasts_, QStringList{text("These stickers are already on this network")});
    }

    void stickersAreOnlyAddedToANetworkThatIsConnected()
    {
        accounts_->replace({account("telegram", "online"), account("whatsapp", "offline", "b"), account("whatsapp", "needs_login", "c"), account("demo", "error", "d")});
        load({sticker("s", {})});
        QVERIFY(!library_->addTo({"s"}, "whatsapp"));
        QCOMPARE(toasts_, QStringList{textWith("{} is not connected: the stickers were not added", "WhatsApp")});
        QVERIFY(!library_->addTo({"s"}, "demo"));
        QVERIFY(!library_->addTo({"s"}, "matrix"));
        // One connected account of several is enough.
        accounts_->replace({account("whatsapp", "connecting", "b"), account("whatsapp", "online", "c")});
        QVERIFY(library_->addTo({"s"}, "whatsapp"));
        QTRY_COMPARE(peer_->asked("file_sticker").size(), 1);
        QCOMPARE(toasts_.size(), 3);
    }

    void whatCouldNotBeChangedIsCounted()
    {
        instead_["remove_sticker"] = {{"reply", "error"}, {"message", "no"}};
        library_->applyToAll({"one"}, "remove_sticker");
        QTRY_COMPARE(toasts_.size(), 1);
        library_->applyToAll({"one", "two"}, "remove_sticker");
        QTRY_COMPARE(toasts_.size(), 2);
        QCOMPARE(toasts_[0], textCount("{} sticker could not be changed", "{} stickers could not be changed", 1));
        QCOMPARE(toasts_[1], textCount("{} sticker could not be changed", "{} stickers could not be changed", 2));
        QVERIFY(toasts_[0] != textWith("{} stickers could not be changed", "1"));
    }

    void theSyncIsToldAsTheDaemonSaysIt()
    {
        report(status(true, true, 3, 4));
        QCOMPARE(library_->syncText(), textWith("Copying… {} left", "4"));
        QCOMPARE(library_->syncDone(), 0.0);
        // Nothing can be taken back while it works.
        QCOMPARE(library_->syncCopies(), 0);
        report(status(true, true, 6, 1));
        QCOMPARE(library_->syncDone(), 0.75);

        // The switch was turned off here: it finishes the copy it was making.
        instead_["set_sticker_sync"] = {{"reply", "sticker_sync"}, {"status", status(false, true, 6, 1)}};
        library_->setSync(false);
        QTRY_VERIFY(!library_->syncOn());
        QCOMPARE(library_->syncText(), textWith("{} is missing 1 sticker", "Telegram"));
        QVERIFY(library_->syncDone() < 0);
        report(status(false, false, 6, 1));
        QCOMPARE(library_->syncCopies(), 6);

        // Taken back, also while that waits its turn.
        instead_["undo_sticker_sync"] = {{"reply", "sticker_sync"}, {"status", status(false, true, 6, 1, true)}};
        library_->undoSync();
        QTRY_COMPARE(library_->syncText(), textWith("Removing the copies… {} left", "6"));
        QCOMPARE(library_->syncCopies(), 0);
        report(status(false, true, 3, 4, true));
        QCOMPARE(library_->syncDone(), 0.5);
        report(status(false, false, 3, 4, true));
        QCOMPARE(library_->syncText(), text("Some copies are still to be removed"));
        QCOMPARE(library_->syncCopies(), 3);
        report(status(false, false, 0, 0));
        QCOMPARE(library_->syncText(), text("Every network already has every sticker"));
    }

    // The first favourites, to begin a conversation with one tap.
    void aConversationBeginsWithTheFavourites()
    {
        QJsonArray all;
        for (const char *id : {"a", "b", "c", "d", "e"}) {
            QJsonObject one = sticker(id, {});
            one["favorite"] = QLatin1String(id) != QLatin1String("b");
            all.append(one);
        }
        load(all);
        QStringList offered;
        for (const QVariant &one : library_->greetings())
            offered.append(one.toMap().value("id").toString());
        QCOMPARE(offered, QStringList({"a", "c", "d"}));
        load({sticker("a", {})});
        QVERIFY(library_->greetings().isEmpty());
    }

    void importedStickersShowNextToASingleNetwork()
    {
        accounts_->replace({account("whatsapp", "online")});
        load({sticker("native", {"whatsapp"})});
        StickerView panel;
        see(panel);
        QVERIFY(panel.sources().isEmpty());
        QCOMPARE(panel.shown(), QStringList{"native"});
        // Now there are sources to tell apart, and the panel shows them all
        // instead of hiding the new ones.
        load({sticker("native", {"whatsapp"}), sticker("imported", {})});
        QCOMPARE(panel.source(), "all");
        QCOMPARE(panel.sources().size(), 3);
        QCOMPARE(panel.shown().size(), 2);
        // The one the user chose stays.
        panel.setSource("own");
        load({sticker("native", {"whatsapp"}), sticker("imported", {}), sticker("more", {})});
        QCOMPARE(panel.source(), "own");
        QCOMPARE(panel.shown().size(), 2);
        // Until it is gone.
        load({sticker("native", {"whatsapp"})});
        QCOMPARE(panel.shown(), QStringList{"native"});
        load({sticker("native", {"whatsapp"}), sticker("imported", {})});
        QCOMPARE(panel.source(), "all");
    }

    void thePanelOpensOnEmojiWithoutStickers()
    {
        accounts_->replace({account("whatsapp", "online"), account("signal", "online")});
        load({});
        StickerView panel;
        see(panel);
        QCOMPARE(tabs(panel), QStringList{"emoji"});
        QVERIFY(panel.emoji());
        // Only for as long as there are none.
        StickerView searched;
        see(searched);
        searched.setQuery("gato");
        load({sticker("one", {"whatsapp"})});
        QVERIFY(!panel.emoji());
        QCOMPARE(tabs(panel), (QStringList{"emoji", "loose"}));
        // Unless one is looked for there, also once that is over.
        QVERIFY(searched.emoji());
        searched.setQuery("");
        QVERIFY(searched.emoji());
        // Or they are what the user wants.
        panel.turnTo("emoji");
        QCOMPARE(panel.current(), "emoji");
        load({sticker("one", {"whatsapp"}), sticker("two", {"whatsapp"})});
        QVERIFY(panel.emoji());
        // Of a network there are its stickers.
        panel.setSource("whatsapp");
        QVERIFY(!panel.emoji());
        QCOMPARE(panel.shown().size(), 2);

        StickerView manager;
        manager.setManaging(true);
        see(manager);
        QCOMPARE(manager.keys(), QStringList{"loose"});
        load({});
        QVERIFY(!manager.emoji() && manager.empty());
    }

    // While nobody sees any sticker, what changes is only read later.
    void theLibraryIsReadWhileItIsLookedAt()
    {
        QTest::qWait(30);
        QCOMPARE(peer_->asked("list_stickers").size(), 0);
        library_->look(&looker_, true);
        QTRY_COMPARE(peer_->asked("list_stickers").size(), 1);
        QTRY_VERIFY(library_->stock().known);
        QVERIFY(!library_->stock().packs);
        library_->look(&looker_, false);
        peer_->say({{"event", "stickers"}});
        peer_->say({{"event", "stickers"}});
        QTest::qWait(30);
        QCOMPARE(peer_->asked("list_stickers").size(), 1);
        library_->look(&looker_, true);
        QTRY_COMPARE(peer_->asked("list_stickers").size(), 2);
        // One that is there already is not read for the next one who looks.
        StickerView panel;
        see(panel);
        QTest::qWait(30);
        QCOMPARE(peer_->asked("list_stickers").size(), 2);
        // Not even asked for with a daemon that knows no packs.
        QVERIFY(peer_->asked("list_sticker_packs").isEmpty());
        QVERIFY(!panel.groupable());
    }

    // While stickers are copied something changes all the time.
    void whatChangesMeanwhileIsReadAfterwards()
    {
        load({sticker("one", {})});
        // It was told of a change while it read them for the first time.
        QTRY_COMPARE_WITH_TIMEOUT(peer_->asked("list_stickers").size(), 2, 2000);
        QTest::qWait(100);
        stickers_ = {sticker("one", {}), sticker("two", {})};
        // Two at once: the second one comes before the answer to the first.
        peer_->say({{"event", "stickers"}});
        peer_->say({{"event", "stickers"}});
        QTRY_COMPARE(library_->all().size(), 2);
        const qsizetype asked = peer_->asked("list_stickers").size();
        stickers_.append(sticker("three", {}));
        QTest::qWait(100);
        // Not at once, but soon.
        QCOMPARE(peer_->asked("list_stickers").size(), asked);
        QTRY_COMPARE_WITH_TIMEOUT(library_->all().size(), 3, 2000);
        QTest::qWait(600);
        QCOMPARE(peer_->asked("list_stickers").size(), asked + 1);
    }

    // The view of a panel is there while the panel is closed, and looks again
    // each time it is opened.
    void whoLooksAgainIsHeldOnce()
    {
        struct Looker : QObject {
            int heard() const { return receivers(SIGNAL(destroyed(QObject *))); }
        };
        auto looker = std::make_unique<Looker>();
        for (int i = 0; i < 3; ++i) {
            library_->look(looker.get(), true);
            library_->look(looker.get(), true);
            QCOMPARE(looker->heard(), 1);
            library_->look(looker.get(), false);
            QCOMPARE(looker->heard(), 0);
        }
        library_->look(looker.get(), true);
        QTRY_VERIFY(library_->stock().known);
        const qsizetype asked = peer_->asked("list_stickers").size();
        // Nobody looks once it is gone.
        looker.reset();
        peer_->say({{"event", "stickers"}});
        QTest::qWait(30);
        QCOMPARE(peer_->asked("list_stickers").size(), asked);
    }

    // One that failed is asked for again by the next one who looks.
    void whatCouldNotBeReadIsAskedForAgain()
    {
        instead_["list_stickers"] = {{"reply", "error"}, {"message", "No route"}};
        library_->look(&looker_, true);
        QTRY_COMPARE(toasts_, QStringList{text("Could not load the stickers")});
        QVERIFY(!library_->stock().known);
        instead_.clear();
        library_->look(&looker_, false);
        library_->look(&looker_, true);
        QTRY_VERIFY(library_->stock().known);
    }

    void theGroupingIsThatOfTheSettings()
    {
        knowPacks();
        packs_ = {pack("a", 1, 1), pack("b", 1, 1, "absent", "user:1")};
        folders_ = {QJsonObject{{"id", "user:1"}, {"name", "For work"}, {"position", 1}, {"fixed", false}}};
        load({of("a", 0, sticker("a1", {"telegram"})), of("b", 0, sticker("b1", {"telegram"}))});
        StickerView panel;
        see(panel);
        QVERIFY(panel.groupable());
        QCOMPARE(panel.keys(), (QStringList{"pack:a", "pack:b"}));
        panel.setGrouping("folder");
        QTRY_COMPARE(peer_->asked("set_settings").size(), 1);
        QCOMPARE(peer_->asked("set_settings").first().value("changes")["stickers"]["grouping"].toString(), "folder");
        // Also when it is chosen somewhere else.
        peer_->say({{"event", "settings"}, {"settings", QJsonObject{{"stickers", QJsonObject{{"grouping", "all"}}}}}, {"status", QJsonObject{}}});
        QTRY_COMPARE(panel.keys(), QStringList{"everything"});
        peer_->say({{"event", "settings"}, {"settings", QJsonObject{{"stickers", QJsonObject{{"grouping", "folder"}}}}}, {"status", QJsonObject{}}});
        QTRY_COMPARE(panel.keys(), (QStringList{"folder:installed", "folder:user:1"}));
        QCOMPARE(panel.about("folder:user:1")["folder"].toString(), "user:1");
        QCOMPARE(panel.about("folder:user:1", 0)["pack"].toString(), "b");
    }

    // Two by two, four in a row, and only what is near the 200 that are seen.
    void whatIsNearIsMadeAndWhatComesNearIsDownloaded()
    {
        knowPacks();
        packs_ = {pack("a", 40, 40), pack("b", 0, 8), pack("c", 0, 8), pack("d", 0, 8)};
        QJsonArray all;
        for (int i = 0; i < 40; ++i)
            all.append(of("a", i, sticker(qPrintable(QString::number(i)), QJsonArray{"telegram"})));
        load(all);
        StickerView panel;
        see(panel);
        QSignalSpy went(&panel, &StickerView::wentTo);
        QCOMPARE(panel.head()["key"].toString(), "pack:a");
        // Ten rows of the first one, and two of each of the others with its
        // heading.
        QCOMPARE(panel.contentHeight(), 10 * 80 + 8 + 3 * (44 + 2 * 80 + 8));
        QCOMPARE(panel.tiles()->rowCount(), 4 * 4);
        QTest::qWait(30);
        QVERIFY(peer_->asked("fetch_pack").isEmpty());

        panel.setTop(520);
        QTRY_COMPARE(peer_->asked("fetch_pack").size(), 1);
        QCOMPARE(peer_->asked("fetch_pack").first()["pack"].toString(), "b");
        QCOMPARE(panel.lines()->rowCount(), 1);
        // Gone to, it has the heading on top, and what is under it comes too:
        // two at the same time.
        panel.turnTo("pack:b");
        QCOMPARE(went.last().first().toReal(), 808.0 + 44);
        QCOMPARE(panel.current(), "pack:b");
        QTRY_COMPARE(peer_->asked("fetch_pack").size(), 2);
        // The last one cannot get to the top, and is the one in sight all the
        // same, until the user goes on.
        panel.turnTo("pack:d");
        QCOMPARE(panel.top(), panel.contentHeight() - 200);
        QCOMPARE(panel.current(), "pack:d");
        QCOMPARE(panel.head()["key"].toString(), "pack:c");
        panel.setTop(panel.top() - 40);
        QCOMPARE(panel.current(), "pack:c");
        QTest::qWait(30);
        QCOMPARE(peer_->asked("fetch_pack").size(), 2);

        // One is here: it is the turn of the next. What was in sight stays.
        const qreal top = panel.top();
        const qint64 last = peer_->idOf("fetch_pack");
        peer_->reply(last, {{"reply", "error"}, {"message", "No route"}});
        QTRY_COMPARE(peer_->asked("fetch_pack").size(), 3);
        QCOMPARE(peer_->asked("fetch_pack").last()["pack"].toString(), "d");
        QCOMPARE(toasts_, QStringList{});
        QCOMPARE(panel.current(), "pack:c");
        QVERIFY(panel.top() > top - 1);
        const auto failures = [&] {
            int count = 0;
            for (const Rows::Row &row : panel.lines()->rows())
                count += row.key.endsWith(" failure");
            return count;
        };
        QCOMPARE(failures(), 1);
        // The user wants it again: now they are told why.
        panel.tryAgain("pack:c");
        QCOMPARE(failures(), 0);
        peer_->reply(peer_->idOf("fetch_pack"), {{"reply", "ok"}});
        QTRY_COMPARE(peer_->asked("fetch_pack").size(), 4);
        QCOMPARE(peer_->asked("fetch_pack").last()["pack"].toString(), "c");
        peer_->reply(peer_->idOf("fetch_pack"), {{"reply", "error"}, {"message", "No route"}});
        QTRY_COMPARE(toasts_, QStringList{text("Could not load the stickers")});
    }

    // What is shown and what is said to be shown are the same thing.
    void anotherGroupingBeginsAtTheTop()
    {
        knowPacks();
        packs_ = {pack("a", 40, 40), pack("b", 40, 40)};
        QJsonArray all;
        for (const char *name : {"a", "b"})
            for (int i = 0; i < 40; ++i)
                all.append(of(name, i, sticker(qPrintable(name + QString::number(i)), QJsonArray{"telegram"})));
        load(all);
        StickerView panel;
        see(panel);
        panel.turnTo("pack:b");
        QCOMPARE(panel.current(), "pack:b");
        // Of another width it is still what is in sight.
        panel.setWidth(240);
        QCOMPARE(panel.current(), "pack:b");
        QCOMPARE(panel.head()["key"].toString(), "pack:b");
        // Changed while nobody looks, too.
        panel.setLooked(false);
        for (const char *grouping : {"folder", "pack"}) {
            peer_->say({{"event", "settings"}, {"settings", QJsonObject{{"stickers", QJsonObject{{"grouping", grouping}}}}}, {"status", QJsonObject{}}});
            QTRY_COMPARE(library_->grouping(), grouping);
        }
        panel.setLooked(true);
        QCOMPARE(panel.top(), 0.0);
        QCOMPARE(panel.current(), "pack:a");
        QCOMPARE(panel.head()["key"].toString(), "pack:a");
    }

    // With the last favourite its tab goes, and what it narrowed is whole again.
    void theFavouritesAreLeftWithTheLastOne()
    {
        knowPacks();
        packs_ = {pack("a", 2, 2)};
        QJsonObject liked = of("a", 0, sticker("a1", {"telegram"}));
        liked["favorite"] = true;
        const QJsonObject other = of("a", 1, sticker("a2", {"telegram"}));
        load({liked, other});
        StickerView panel;
        see(panel);
        peer_->say({{"event", "settings"}, {"settings", QJsonObject{{"stickers", QJsonObject{{"grouping", "all"}}}}}, {"status", QJsonObject{}}});
        QTRY_COMPARE(panel.keys(), QStringList{"everything"});
        QVERIFY(tabs(panel).contains("only:favorites"));
        panel.turnTo("only:favorites");
        QCOMPARE(panel.chosen(), "only:favorites");
        QCOMPARE(panel.shown(), QStringList{"a1"});
        liked["favorite"] = false;
        load({liked, other});
        QTRY_VERIFY(!tabs(panel).contains("only:favorites"));
        QCOMPARE(panel.chosen(), QString());
        QCOMPARE(panel.shown(), (QStringList{"a1", "a2"}));
        QVERIFY(!panel.empty());
    }

    void aPackWaitsForAYesInWhatsapp()
    {
        const StickerPack one{"a", "A", {}, {}, "installed", "stickers", {}, 40, 0, false, {{"whatsapp", "absent", {}, 0, 2}}};
        shelf::Stock stock;
        stock.packs = QList<StickerPack>{one};
        stock.known = true;
        const QJsonArray accounts{QJsonObject{{"id", "whatsapp-native"}, {"protocol", "whatsapp"}}};
        shelf::Look look;
        look.accounts = accounts;
        // There is one network only, and it still may take the pack.
        const QList<shelf::Section> sections = stock.sections(look);
        QCOMPARE(sections.size(), 1);
        QCOMPARE(sections[0].marks.size(), 1);
        QCOMPARE(sections[0].marks[0].step, shelf::Mark::Approve);
        QCOMPARE(sections[0].marks[0].says, "a");
        QVERIFY(networks::forStickers(accounts).isEmpty());
        const auto uses = [&](const char *mode, bool chats) {
            return networks::uses(accounts[0].toObject(), {{"accounts", QJsonObject{{"whatsapp", mode}, {"whatsapp_chats", chats}}}});
        };
        QVERIFY(uses("arton", true) && !uses("arton", false) && !uses("bridge", true));
    }

    void aTapOnAMarkIsASwitch()
    {
        knowPacks();
        packs_ = {pack("a", 1, 1, "copied"), pack("b", 1, 1, "refused", "mine")};
        load({of("a", 0, sticker("a1", {"telegram", "whatsapp"})), of("b", 0, sticker("b1", {"telegram"}))});
        StickerView panel;
        see(panel);
        QSignalSpy asks(&panel, &StickerView::asks), off(library_.get(), &Library::tookOff);
        // Of the account itself: only after a yes.
        panel.tapMark("pack:a", "telegram");
        QCOMPARE(asks.size(), 1);
        QCOMPARE(asks.first()[0].toString(), textWith("Remove this pack from your {} account?", "Telegram"));
        QTest::qWait(30);
        QVERIFY(peer_->asked("set_pack_network").isEmpty());
        // A copy at once, with a way back.
        packs_ = {pack("a", 1, 1, "working"), pack("b", 1, 1, "refused", "mine")};
        panel.tapMark("pack:a", "whatsapp");
        QTRY_COMPARE(off.size(), 1);
        QCOMPARE(off.first()[0].toString(), textWith("Removed from {}", "WhatsApp"));
        const QJsonObject asked = peer_->asked("set_pack_network").first();
        QVERIFY(asked["pack"].toString() == "a" && !asked.contains("folder") && asked["network"].toString() == "whatsapp" && !asked["present"].toBool(true));
        // What the reply says shows, and nothing is done to one that works.
        QCOMPARE(panel.head()["marks"].toList()[1].toMap()["look"].toString(), "busy");
        panel.tapMark("pack:a", "whatsapp");
        // Why another is not possible, and then it is tried.
        panel.tapMark("pack:b", "whatsapp");
        QCOMPARE(toasts_, QStringList{"It is full"});
        QCOMPARE(peer_->asked("set_pack_network").size(), 1);
        panel.tapMark("pack:b", "whatsapp");
        QTRY_COMPARE(peer_->asked("set_pack_network").size(), 2);
        QVERIFY(peer_->asked("set_pack_network").last()["present"].toBool());
        // It could not be done.
        instead_["set_pack_network"] = {{"reply", "error"}, {"message", "No route"}};
        library_->setOnNetwork("folder:mine", "whatsapp", false, true);
        QTRY_COMPARE(toasts_.last(), text("Could not change the stickers"));
        QCOMPARE(peer_->asked("set_pack_network").last()["folder"].toString(), "mine");
        QCOMPARE(off.size(), 1);
    }

    void onlyTheDirectRouteOffersWhatsappAsASyncTarget()
    {
        peer_->hello["features"] = QJsonArray{"transfers", "settings", "storage", "packs", "whatsapp_mode"};
        QSignalSpy greeted(link_.get(), &Link::greeted);
        peer_->drop();
        QVERIFY(greeted.wait(3000));
        accounts_->replace({account("telegram", "online"), account("whatsapp", "offline", "b")});
        load({sticker("one", {"telegram"}), sticker("two", {"whatsapp"})});
        StickerView manager;
        manager.setManaging(true);
        see(manager);
        for (const char *route : {"arton", "bridge", "matrix", "none"}) {
            peer_->say({{"event", "settings"}, {"settings", QJsonObject{{"accounts", QJsonObject{{"whatsapp", route}}}}}, {"status", QJsonObject{}}});
            QTRY_COMPARE(settings_->value("accounts.whatsapp").toString(), route);
            const auto n = QLatin1String(route) == QLatin1String("bridge") ? 2 : 1;
            QCOMPARE(manager.targets(true).size(), n);
            QCOMPARE(manager.targets(false).size(), n);
            QCOMPARE(manager.describe("one")["networks"].toList().size(), n - 1);
            QCOMPARE(manager.shown().size(), 2);
        }
    }

    void localNamesAndSelectionOnlyApplyToVisibleStickers()
    {
        knowPacks();
        QVERIFY(!library_->canRenamePacks());
        peer_->hello["features"] = QJsonArray{"transfers", "settings", "storage", "packs", "pack_aliases"};
        QSignalSpy greeted(link_.get(), &Link::greeted);
        peer_->drop();
        QVERIFY(greeted.wait(3000));
        QVERIFY(library_->canRenamePacks());
        accounts_->replace({account("telegram", "online"), account("whatsapp", "online", "b")});
        QJsonObject named = pack("a", 1, 1);
        named["original_title"] = "Source";
        packs_ = {named, pack("b", 1, 1)};
        load({of("a", 0, sticker("a1", {"telegram"})), of("b", 0, sticker("b1", {"whatsapp"}))});
        StickerView manager;
        manager.setManaging(true);
        see(manager);
        QVERIFY(manager.about("pack:a")["acts"].toStringList().contains("restore-pack"));
        QVERIFY(!manager.about("pack:b")["acts"].toStringList().contains("restore-pack"));
        library_->renamePack("a", " New name ");
        library_->restorePackName("a");
        QTRY_COMPARE(peer_->asked("set_pack_alias").size(), 2);
        QCOMPARE(peer_->asked("set_pack_alias").first()["name"].toString(), "New name");
        QVERIFY(peer_->asked("set_pack_alias").last()["name"].isNull());
        manager.pickShown();
        QCOMPARE(manager.picked().size(), 2);
        manager.setSource("telegram");
        QCOMPARE(manager.picked(), QStringList{"a1"});
        manager.setSource("whatsapp");
        QVERIFY(manager.picked().isEmpty());
    }

    void aPackGoesIntoAFolderThatIsMadeForIt()
    {
        knowPacks();
        packs_ = {pack("a", 0, 1)};
        folders_ = {QJsonObject{{"id", "user:1"}, {"name", "One"}, {"position", 0}, {"fixed", false}}};
        load({});
        folders_.append(QJsonObject{{"id", "user:2"}, {"name", "Two"}, {"position", 1}, {"fixed", false}});
        library_->makeFolder("Two", "a");
        QTRY_COMPARE(peer_->asked("set_pack_folder").size(), 1);
        QCOMPARE(peer_->asked("edit_sticker_folder").first()["id"].toString("-"), "");
        QCOMPARE(peer_->asked("set_pack_folder").first()["folder"].toString(), "user:2");
        library_->deleteFolder("user:2");
        QTRY_COMPARE(peer_->asked("edit_sticker_folder").size(), 2);
        QVERIFY(peer_->asked("edit_sticker_folder").last()["name"].isNull());
    }

    void aSelectionIsLeftWhenItIsOver()
    {
        load({sticker("one", {}), sticker("two", {}), sticker("three", {})});
        StickerView manager;
        manager.setManaging(true);
        see(manager);
        manager.pick("one");
        QVERIFY(manager.selecting());
        manager.pick("one");
        // Nothing is, and one more can be.
        QVERIFY(manager.selecting() && manager.picked().isEmpty());
        manager.pickShown();
        QCOMPARE(manager.picked().size(), 3);
        QCOMPARE(manager.tiles()->rows().first().values.last().toBool(), true);
        // What is gone is no longer selected.
        load({sticker("one", {})});
        QCOMPARE(manager.picked(), QStringList{"one"});
        manager.pickShown();
        QVERIFY(!manager.selecting() && manager.picked().isEmpty());
        manager.pick("one");
        load({});
        QVERIFY(!manager.selecting());
    }

    // What stays in a list is the same row, so that what shows it stays too.
    void rowsAreMovedAndToldAnew()
    {
        Rows rows({"name", "count"}, nullptr);
        QSignalSpy in(&rows, &Rows::rowsInserted), out(&rows, &Rows::rowsRemoved), moved(&rows, &Rows::rowsMoved), changed(&rows, &Rows::dataChanged), reset(&rows, &Rows::modelReset);
        const auto show = [&](const QList<std::pair<QString, int>> &all) {
            QList<Rows::Row> list;
            for (const auto &[key, count] : all)
                list.append({key, {key, count}});
            rows.show(list);
            QCOMPARE(rows.rowCount(), all.size());
            for (int i = 0; i < all.size(); ++i) {
                QCOMPARE(rows.data(rows.index(i), Qt::UserRole).toString(), all[i].first);
                QCOMPARE(rows.data(rows.index(i), Qt::UserRole + 1).toInt(), all[i].second);
            }
        };
        show({{"a", 1}, {"b", 1}, {"c", 1}});
        QCOMPARE(in.size(), 1);
        show({{"a", 1}, {"b", 1}, {"c", 1}});
        QCOMPARE(in.size() + out.size() + moved.size() + changed.size(), 1);
        show({{"b", 2}, {"c", 1}, {"d", 1}, {"e", 1}});
        QCOMPARE(QList<qsizetype>({in.size(), out.size(), moved.size(), changed.size()}), QList<qsizetype>({2, 1, 0, 1}));
        show({{"e", 1}, {"c", 1}, {"b", 2}});
        QVERIFY(moved.size() > 0 && reset.isEmpty());
        show({});
        show({{"x", 1}});
    }
};

CONFLUENCE_TEST(LibraryTest, "library")
#include "library.moc"
