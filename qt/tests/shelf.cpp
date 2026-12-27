// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#include "Shelf.h"

#include "Tests.h"
#include "Texts.h"

using namespace shelf;
using Lies = QStringList;

// How the stickers lie, what their marks and menus do, and which packs are
// downloaded while they are looked at.
class ShelfTest : public QObject
{
    Q_OBJECT

    static QJsonObject account(const char *id, const char *protocol, const char *state = "online")
    {
        return {{"id", id}, {"label", id}, {"protocol", protocol}, {"state", QJsonObject{{"state", state}}}};
    }
    static QJsonArray both() { return {account("t", "telegram"), account("w", "whatsapp")}; }
    static Sticker sticker(const QString &id, const QString &pack, int position, const QStringList &networks)
    {
        Sticker one{id, QStringLiteral("/stickers/%1.webp").arg(id), pack.toUpper()};
        one.networks = networks;
        one.packId = pack;
        one.position = position;
        return one;
    }
    static StickerPack pack(const QString &id, const QString &folder, int have, int count, const QList<QStringList> &on)
    {
        StickerPack one{id, id.toUpper(), {}, {}, folder, QStringLiteral("stickers"), {}, count, have};
        for (const QStringList &state : on)
            one.on.append({state[0], state[1], {}, state[1] == "native" || state[1] == "copied" ? count : 0});
        return one;
    }
    // Two packs of Telegram, the second one with nothing here yet, an imported
    // one that is copied to Telegram, one sticker that is in none, and one that
    // was sent and is a favourite.
    static Stock stock()
    {
        Stock all;
        all.stickers = {sticker("loose", {}, 0, {"whatsapp"}), sticker("a2", "a", 1, {"telegram"}), sticker("a1", "a", 0, {"telegram", "whatsapp"}), sticker("c1", "c", 0, {"telegram"})};
        all.stickers[1].lastUsed = 5;
        all.stickers[1].keywords = QStringList{"❤️"};
        all.stickers[2].favorite = true;
        all.packs = {pack("a", "user:1", 2, 2, {{"telegram", "native"}, {"whatsapp", "copied"}}), pack("b", "installed", 0, 3, {{"telegram", "native"}, {"whatsapp", "absent"}}),
            pack("c", "imported", 1, 1, {{"telegram", "copied"}, {"whatsapp", "excluded"}})};
        all.folders = {{"user:2", "Nothing", 2}, {"user:1", "For work", 1}, {"installed", {}, 3, true}};
        all.known = true;
        return all;
    }
    static Look look(Grouping grouping, const QString &source = QStringLiteral("all")) { return {source, grouping, {}, {}, both(), true}; }
    // Each section as "Title = what is in it", with a dot for each sticker that
    // is not here.
    static Lies lies(const QList<Section> &sections)
    {
        Lies out;
        for (const Section &section : sections) {
            QStringList parts;
            for (const Part &part : section.parts) {
                QStringList tiles;
                for (const Tile &tile : part.tiles)
                    tiles.append(tile.gap ? QStringLiteral(".") : tile.sticker.id);
                parts.append((part.title.isEmpty() ? QString() : part.title + ": ") + tiles.join(' '));
            }
            out.append(section.title + " = " + parts.join(" | "));
        }
        return out;
    }
    static QStringList titles(const QList<Section> &sections)
    {
        QStringList out;
        for (const Section &section : sections)
            out.append(section.title);
        return out;
    }
    static int marks(const Stock &all, Grouping grouping, const QJsonArray &accounts)
    {
        Look how = look(grouping);
        how.accounts = accounts;
        int count = 0;
        for (const Section &section : all.sections(how))
            count += int(section.marks.size());
        return count;
    }

private Q_SLOTS:
    void byPackThereIsASectionForEachAndOneForTheRest()
    {
        const Stock all = stock();
        const QList<Section> sections = all.sections(look(Grouping::Pack));
        QCOMPARE(lies(sections), (Lies{text("Recent") + " = a2", text("Favourites") + " = a1", "A = a1 a2", "B = . . .", "C = c1", text("Loose stickers") + " = loose"}));
        QCOMPARE(sections[3].count, 3);
        // Only packs have marks.
        QList<int> marks;
        for (const Section &section : sections) {
            QVERIFY(!section.headless);
            marks.append(int(section.marks.size()));
        }
        QCOMPARE(marks, (QList<int>{0, 0, 2, 2, 2, 0}));
        // The network comes first. What a pack still lacks is where the pack is.
        QCOMPARE(lies(all.sections(look(Grouping::Pack, "whatsapp"))), (Lies{text("Favourites") + " = a1", "A = a1", text("Loose stickers") + " = loose"}));
        QCOMPARE(lies(all.sections(look(Grouping::Pack, "telegram"))), (Lies{text("Recent") + " = a2", text("Favourites") + " = a1", "A = a1 a2", "B = . . .", "C = c1"}));
    }

    void byFolderTheFixedOnesComeFirstAndNameTheirPacks()
    {
        const Stock all = stock();
        const QList<Section> sections = all.sections(look(Grouping::Folder));
        QCOMPARE(lies(sections), (Lies{text("Favourites") + " = a1", text("Recent") + " = a2", text("Installed") + " = B: . . .", text("Imported") + " = C: c1", text("Loose stickers") + " = loose", "For work = A: a1 a2", "Nothing = "}));
        // Those of the user can be renamed.
        for (int i = 0; i < sections.size(); ++i)
            QCOMPARE(sections[i].folder.value_or("-"), i == 5 ? "user:1" : i == 6 ? "user:2" : "-");
        // Where nothing can be done with an empty one it is not there, and nor
        // is it among the stickers of one network.
        Look plain = look(Grouping::Folder);
        plain.managing = false;
        QVERIFY(!titles(all.sections(plain)).contains("Nothing"));
        QVERIFY(!titles(all.sections(look(Grouping::Folder, "telegram"))).contains("Nothing"));
        QCOMPARE(all.ownFolders().size(), 2);
        QCOMPARE(all.ownFolders().first().id, "user:1");
    }

    void byFolderTheLoosePacksLieWithTheLooseStickers()
    {
        // One that was taken off its network, one that was only looked at, and
        // one in a folder that the daemon does not tell of.
        Stock all;
        all.known = true;
        all.packs = {pack("off", "loose", 1, 1, {{"telegram", "excluded"}, {"whatsapp", "absent"}}), pack("seen", "loose", 0, 2, {{"telegram", "absent"}, {"whatsapp", "absent"}}),
            pack("lost", "user:9", 1, 1, {{"telegram", "native"}})};
        const QList<Sticker> inPacks{sticker("o1", "off", 0, {}), sticker("l1", "lost", 0, {"telegram"})};
        all.stickers = inPacks + QList<Sticker>{sticker("alone", {}, 0, {})};
        const QList<Section> sections = all.sections(look(Grouping::Folder));
        QCOMPARE(lies(sections), Lies{text("Loose stickers") + " = alone | OFF: o1 | SEEN: . . | LOST: l1"});
        QCOMPARE(sections[0].key, "loose");
        QCOMPARE(sections[0].count, 5);
        QVERIFY(sections[0].marks.isEmpty());
        // Each pack has its menu, the section and the stickers of no pack none.
        QCOMPARE(acts(sections[0].about(), true), QStringList{});
        QCOMPARE(acts(sections[0].about(0), true), QStringList{});
        QCOMPARE(acts(sections[0].about(1), true), (QStringList{"move", "all"}));
        // There may be only packs.
        all.stickers = inPacks;
        QCOMPARE(lies(all.sections(look(Grouping::Folder))), Lies{text("Loose stickers") + " = OFF: o1 | SEEN: . . | LOST: l1"});
        // What is shown of them is of the network that was chosen.
        QCOMPARE(lies(all.sections(look(Grouping::Folder, "telegram"))), Lies{text("Loose stickers") + " = LOST: l1"});
    }

    void allTogetherIsOneGridInTheOrderOfThePacks()
    {
        const Stock all = stock();
        const QList<Section> manager = all.sections(look(Grouping::All, "telegram"));
        QCOMPARE(lies(manager), Lies{text("All stickers") + " = a1 a2 . . . c1"});
        QCOMPARE(manager[0].ready, 3);
        QCOMPARE(manager[0].about().stickers, (QStringList{"a1", "a2", "c1"}));
        Look panel = look(Grouping::All);
        panel.managing = false;
        const QList<Section> sections = all.sections(panel);
        QCOMPARE(lies(sections), (Lies{text("Recent") + " = a2", text("All stickers") + " = a1 a2 . . . c1 loose"}));
        QVERIFY(sections[1].headless && !sections[0].headless);
        QVERIFY(sections[0].marks.isEmpty() && sections[1].marks.isEmpty());
        // What is not here is still known by its pack.
        const auto lacking = [](const Section &section) {
            QStringList out;
            for (const Part::Lack &lack : section.parts[0].lacking())
                out.append(QStringLiteral("%1 %2-%3").arg(lack.pack).arg(lack.from).arg(lack.to));
            return out;
        };
        QCOMPARE(lacking(sections[1]), QStringList{"b 2-5"});
        const QList<Section> byPack = all.sections(look(Grouping::Pack));
        QCOMPARE(lacking(byPack[3]), QStringList{"b 0-3"});
        QCOMPARE(lacking(byPack[4]), QStringList{});
    }

    void aMoodNarrowsEverySectionAndASearchHasOnlyOne()
    {
        const Stock all = stock();
        QCOMPARE(all.moods("all"), QList<int>{0});
        QVERIFY(all.moods("whatsapp").isEmpty());
        Look love = look(Grouping::Pack);
        love.filter = "mood:0";
        QCOMPARE(lies(all.sections(love)), (Lies{text("Recent") + " = a2", "A = a2"}));
        Look liked = look(Grouping::All);
        liked.filter = "favorites";
        QCOMPARE(lies(all.sections(liked)), Lies{text("All stickers") + " = a1"});
        const auto lookFor = [&](const QString &query) {
            Look one = look(Grouping::Folder);
            one.query = query;
            return lies(all.sections(one));
        };
        QCOMPARE(lookFor("a"), Lies{text("Stickers") + " = a2 a1"});
        QCOMPARE(lookFor("love"), Lies{text("Stickers") + " = a2"});
        QCOMPARE(lookFor("nothing like it"), Lies{});
    }

    void withoutPacksTheStickersLieByTheNameOfTheirs()
    {
        Stock all;
        all.known = true;
        all.stickers = {sticker("z1", "z", 0, {}), sticker("own", {}, 0, {}), sticker("a1", "a", 0, {"telegram"})};
        // Whatever the grouping is that another daemon was told.
        for (const Grouping grouping : {Grouping::Pack, Grouping::Folder, Grouping::All}) {
            const QList<Section> sections = all.sections(look(grouping));
            QCOMPARE(lies(sections), (Lies{"A = a1", "Z = z1", text("Loose stickers") + " = own"}));
            for (const Section &section : sections)
                QVERIFY(section.marks.isEmpty() && !section.folder);
        }
        // And before anything is known there are grey places.
        const QList<Section> waits = Stock{}.sections(look(Grouping::Pack));
        QCOMPARE(waits.size(), 1);
        QCOMPARE(waits[0].key, "loading");
        QCOMPARE(waits[0].parts[0].tiles.size(), 12);
        QVERIFY(waits[0].parts[0].lacking().isEmpty());
    }

    void importedStickersShowNextToASingleNetwork()
    {
        // One network linked: it is all there is and nobody picked it.
        const QStringList alone{"whatsapp"}, withOwn{"all", "whatsapp", "own"};
        QCOMPARE(settleSource("all", false, alone), "all");
        // Stickers are imported: there are sources to tell apart now, and the
        // new ones are not hidden.
        QCOMPARE(settleSource("all", false, withOwn), "all");
        // A source the user picked stays, until it is gone.
        QCOMPARE(settleSource("whatsapp", true, withOwn), "whatsapp");
        QCOMPARE(settleSource("own", true, withOwn), "own");
        QCOMPARE(settleSource("own", true, alone), "all");

        Stock all;
        all.stickers = {sticker("native", {}, 0, {"whatsapp"})};
        const QJsonArray one{account("w", "whatsapp")};
        QCOMPARE(all.sources(one), alone);
        all.stickers.append(sticker("imported", {}, 0, {}));
        QCOMPARE(all.sources(one), withOwn);
    }

    void stickersAreOnlyAddedToANetworkThatIsConnected()
    {
        const QJsonArray accounts{account("t", "telegram"), account("b", "whatsapp", "offline"), account("c", "whatsapp", "needs_login"), account("d", "demo", "error")};
        QVERIFY(reachable(accounts, "telegram"));
        QVERIFY(!reachable(accounts, "whatsapp"));
        QVERIFY(!reachable(accounts, "demo"));
        QVERIFY(!reachable(accounts, "matrix"));
        // One connected account of several is enough.
        QVERIFY(reachable({account("b", "whatsapp", "connecting"), account("c", "whatsapp")}, "whatsapp"));
        QVERIFY(!reachable({account("b", "whatsapp", "connecting")}, "whatsapp"));
    }

    void aMarkSaysHowAPackIsOnANetworkAndWhatATapDoes()
    {
        const auto of = [](const char *state, int count = 4, const QString &reason = {}) {
            Stock all;
            all.known = true;
            all.packs = {pack("a", "installed", 0, 4, {})};
            all.packs->first().on = {{"whatsapp", state, reason, count}};
            return all.sections(look(Grouping::Pack)).first().marks.first();
        };
        const auto seen = [&](const char *state) { return std::pair(of(state).look, of(state).step); };
        QCOMPARE(seen("native"), std::pair(QString("full"), Mark::Ask));
        QCOMPARE(of("native").says, textWith("Remove this pack from your {} account?", "WhatsApp"));
        QCOMPARE(seen("copied"), std::pair(QString("ring"), Mark::TakeOff));
        QCOMPARE(seen("absent"), std::pair(QString("dim"), Mark::PutOn));
        QCOMPARE(seen("excluded"), std::pair(QString("out"), Mark::PutOn));
        QCOMPARE(seen("working"), std::pair(QString("busy"), Mark::Nothing));
        // Why it is not possible is told, and is in its name too.
        const Mark refused = of("refused", 0, "Only so many packs");
        QCOMPARE(std::pair(refused.look, refused.step), std::pair(QString("refused"), Mark::Tell));
        QCOMPARE(refused.says, "Only so many packs");
        QCOMPARE(refused.tip, textWith2("{} on {}: not possible", "A", "WhatsApp") + "\nOnly so many packs");
        // Only some of its stickers are there.
        const QString whole = textWith2("{} on {}: copy", "A", "WhatsApp");
        QCOMPARE(of("copied").tip, whole);
        QCOMPARE(of("copied", 3).tip, whole + "\n" + textWith2("{} of {} stickers", "3", "4"));
        QCOMPARE(of("excluded", 3).tip, textWith2("{} on {}: taken out", "A", "WhatsApp"));
    }

    void theMarkOfAFolderIsThatOfAllItsPacks()
    {
        const auto of = [](const QStringList &states) {
            Stock all;
            all.known = true;
            all.packs.emplace();
            for (int i = 0; i < states.size(); ++i)
                all.packs->append(pack(QString::number(i), "mine", 0, 1, {{"telegram", states[i]}, {"whatsapp", "absent"}}));
            return all.sections(look(Grouping::Folder)).first().marks.first();
        };
        const auto seen = [&](const QStringList &states) { return std::pair(of(states).look, of(states).step); };
        QCOMPARE(seen({"copied", "copied"}), std::pair(QString("full"), Mark::TakeOff));
        QCOMPARE(seen({"copied", "absent"}), std::pair(QString("half"), Mark::PutOn));
        QCOMPARE(seen({"native", "refused"}), std::pair(QString("half"), Mark::PutOn));
        QCOMPARE(seen({"absent", "excluded", "refused"}), std::pair(QString("dim"), Mark::PutOn));
        QCOMPARE(seen({"copied", "working"}), std::pair(QString("busy"), Mark::Nothing));
        // It asks once, about all of them, when one is of the account itself.
        QCOMPARE(seen({"native", "copied"}), std::pair(QString("full"), Mark::Ask));
        QCOMPARE(of({"native", "copied"}).says, textWith2("Remove {} packs from your {} account?", "2", "Telegram"));
        QCOMPARE(of({"native"}).says, textWith("Remove this pack from your {} account?", "Telegram"));
    }

    void marksAreForPacksThatCanBeOnAnotherNetwork()
    {
        const Stock all = stock();
        QCOMPARE(marks(all, Grouping::Pack, both()), 6);
        QCOMPARE(marks(all, Grouping::Folder, both()), 6);
        // With one network there is nothing to choose.
        const QJsonArray one{account("t", "telegram")};
        QCOMPARE(marks(all, Grouping::Pack, one), 0);
        QCOMPARE(marks(all, Grouping::Folder, one), 0);
        // Emoji stay on their own network.
        Stock only;
        only.known = true;
        only.packs = {pack("e", "emoji", 0, 2, {{"telegram", "native"}, {"whatsapp", "absent"}})};
        only.packs->first().kind = "emoji";
        QCOMPARE(marks(only, Grouping::Pack, both()) + marks(only, Grouping::Folder, both()), 0);
        QCOMPARE(only.sections(look(Grouping::Folder)).first().title, text("Emoji"));
    }

    void aMenuOffersWhatCanBeDoneThere()
    {
        const Stock all = stock();
        const QList<Section> byPack = all.sections(look(Grouping::Pack)), byFolder = all.sections(look(Grouping::Folder));
        QCOMPARE(acts(byPack[2].about(), true), (QStringList{"move", "all"}));
        QCOMPARE(acts(byPack[2].about(), false), QStringList{"move"});
        QCOMPARE(acts(byPack[2].about(), true, true), (QStringList{"move", "all", "rename-pack"}));
        QCOMPARE(byPack[2].about().stickers, (QStringList{"a1", "a2"}));
        // One that is not here has nothing to select.
        QCOMPARE(acts(byPack[3].about(), true), QStringList{"move"});
        QCOMPARE(acts(byPack[0].about(), true), QStringList{});
        // A folder of the user, a fixed one, and a pack in each.
        QCOMPARE(acts(byFolder[5].about(), true), (QStringList{"rename", "delete"}));
        QCOMPARE(acts(byFolder[2].about(), true), QStringList{});
        const About inside = byFolder[5].about(0);
        QCOMPARE(inside.key, "pack:a");
        QCOMPARE(inside.folder.value_or("-"), "user:1");
        QCOMPARE(acts(inside, true), (QStringList{"move", "all"}));
        About namedPack = inside;
        namedPack.hasAlias = true;
        QCOMPARE(acts(namedPack, false, true), (QStringList{"move", "rename-pack", "restore-pack"}));
        QCOMPARE(byFolder[2].about(0).folder.value_or("-"), "");
        // By name alone a pack cannot be moved.
        Stock named;
        named.known = true;
        named.stickers = {sticker("z1", "z", 0, {})};
        const About about = named.sections(look(Grouping::Pack)).first().about();
        QCOMPARE(acts(about, true), QStringList{"all"});
        QCOMPARE(acts(about, false), QStringList{});
    }

    void aPackHasAnAddressWhenOthersCanOpenIt()
    {
        const auto named = [](const QString &origin, const QString &name, const QString &kind = QStringLiteral("stickers")) {
            Stock all;
            all.known = true;
            all.packs = {pack("a", "installed", 0, 1, {})};
            StickerPack &one = all.packs->first();
            one.origin = origin;
            one.shortName = name;
            one.kind = kind;
            return all.sections(look(Grouping::Pack)).first().about().link;
        };
        QCOMPARE(named("telegram", "Cats"), "https://t.me/addstickers/Cats");
        QCOMPARE(named("telegram", "Cats", "emoji"), "https://t.me/addemoji/Cats");
        QCOMPARE(named("whatsapp", "https://example.org/p"), "https://example.org/p");
        QCOMPARE(named({}, "cats"), "");
        QCOMPARE(named("telegram", {}), "");
    }

    void packsAreBroughtOnceTheyComeNearAndTwoAtATime()
    {
        const QList<Place> places{{"above", 0, 100}, {"seen", 1000, 1100}, {"next", 1300, 1400}, {"below", 1700, 1800}, {"far", 2200, 2300}};
        Bringing bringing;
        // A window 300 high, 1000 down: what is in sight comes first, and what
        // is more than a window away does not come.
        QCOMPARE(bringing.next(places, 1000, 300), (QStringList{"seen", "next"}));
        QCOMPARE(bringing.next(places, 1500, 300), QStringList{});
        bringing.over("seen", {});
        QCOMPARE(bringing.next(places, 1500, 300), QStringList{"below"});
        bringing.over("next", {});
        bringing.over("below", "No route");
        // Each is asked for once, also one that failed, until the user wants it.
        QCOMPARE(bringing.next(places, 1500, 300), QStringList{});
        QCOMPARE(bringing.failure("below"), "No route");
        bringing.again("below");
        QCOMPARE(bringing.next(places, 1500, 300), QStringList{"below"});
        QVERIFY(!bringing.hasFailed("below"));
    }

    void aPackThatGrowsIsBroughtAgain()
    {
        Bringing bringing;
        const QList<Place> place{{"b", 0, 50}};
        const auto with = [](int have) {
            Stock all;
            all.packs = {pack("b", "installed", have, 3, {})};
            return all;
        };
        QCOMPARE(bringing.next(place, 0, 300), QStringList{"b"});
        bringing.over("b", {});
        bringing.lookAt(with(2));
        QCOMPARE(bringing.next(place, 0, 300), QStringList{});
        bringing.lookAt(with(3));
        QCOMPARE(bringing.next(place, 0, 300), QStringList{"b"});
    }

    void theSyncSaysWhatItDoes()
    {
        const auto lack = [](const char *network, int count) { return QJsonObject{{"network", network}, {"count", count}}; };
        const auto say = [](QJsonObject status, const QJsonObject &more = {}) {
            for (auto one = more.begin(); one != more.end(); ++one)
                status[one.key()] = one.value();
            return syncSentence(status, both());
        };
        const QJsonObject status{{"pending", QJsonArray{lack("telegram", 6), lack("whatsapp", 1)}}, {"copied", 3}};
        const QString lacks = textWith2("{} is missing {} stickers", "Telegram", "6") + " · " + textWith("{} is missing 1 sticker", "WhatsApp");
        QCOMPARE(say(status), lacks);
        // Copying everything, or only what the user asked for.
        QCOMPARE(say(status, {{"enabled", true}, {"running", true}}), textWith("Copying… {} left", "7"));
        QCOMPARE(say(status, {{"asked", 2}, {"running", true}}), textWith("Copying… {} left", "2"));
        // With the sync off, what it still ends is none of these.
        QCOMPARE(say(status, {{"running", true}}), lacks);
        // Taking the copies back.
        QCOMPARE(say(status, {{"removing", true}, {"running", true}}), textWith("Removing the copies… {} left", "3"));
        QCOMPARE(say(status, {{"removing", true}}), text("Some copies are still to be removed"));
        // One pack was taken off a network while the others are kept alike.
        QCOMPARE(say({{"removing", true}, {"running", true}, {"enabled", true}, {"copied", 3}}), text("Some copies are still to be removed"));
        // Nothing going on.
        QCOMPARE(say({{"enabled", true}}), text("Up to date"));
        QCOMPARE(say({}), text("Every network already has every sticker"));
        QCOMPARE(say({{"enabled", true}, {"failed", 4}}), text("Up to date") + " · " + textWith("{} could not be copied", "4"));
    }

    void progressIsToldFromTheMostThatWasLeft()
    {
        Progress progress;
        const auto after = [&](int left) {
            progress = progress.after(left);
            return progress.fraction();
        };
        QVERIFY(after(0) < 0);
        QCOMPARE(after(8), 0.0);
        QCOMPARE(after(6), 0.25);
        QCOMPARE(after(2), 0.75);
        // There is more to do than before.
        QCOMPARE(after(10), 0.0);
        QCOMPARE(after(5), 0.5);
        // It begins again from nothing.
        QVERIFY(after(0) < 0);
        QCOMPARE(after(4), 0.0);
        QCOMPARE(after(1), 0.75);
    }

    void theStripOffersWhatTheGroupingShows()
    {
        const Stock all = stock();
        const auto tabs = [&](Grouping grouping, bool favorites = true) {
            QStringList out;
            Look panel = look(grouping);
            panel.managing = grouping != Grouping::All;
            for (const Tab &tab : strip(grouping, all.sections(panel), all.moods("all"), favorites))
                out.append(tab.id);
            return out;
        };
        QCOMPARE(tabs(Grouping::Pack), (QStringList{"emoji", "recent", "favorites", "only:mood:0", "pack:a", "pack:b", "pack:c", "loose"}));
        QCOMPARE(tabs(Grouping::Folder), (QStringList{"emoji", "favorites", "recent", "folder:installed", "folder:imported", "loose", "folder:user:1", "folder:user:2"}));
        QCOMPARE(tabs(Grouping::All), (QStringList{"emoji", "recent", "only:favorites", "only:mood:0"}));
        QCOMPARE(tabs(Grouping::All, false), (QStringList{"emoji", "recent", "only:mood:0"}));
        // A pack without a picture of its own shows its first sticker.
        QCOMPARE(all.sections(look(Grouping::Pack))[2].picture, "/stickers/a1.webp");
        QCOMPARE(all.sections(look(Grouping::Pack))[3].picture, "");
    }

    void aFolderThatWasJustMadeIsToldFromTheOthers()
    {
        const QList<StickerFolder> folders{{"installed", {}, 0, true}, {"user:1", "One", 1}, {"user:3", "Two", 2}, {"masks", {}, 3, true}};
        QCOMPARE(newAmong(folders, {"user:1"}), "user:3");
        QCOMPARE(newAmong(folders, {}), "user:3");
        QCOMPARE(newAmong(folders, {"user:1", "user:3"}), "");
    }
};

CONFLUENCE_TEST(ShelfTest, "shelf")
#include "shelf.moc"
