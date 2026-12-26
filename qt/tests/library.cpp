// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#include "StickerView.h"

#include "Accounts.h"
#include "Link.h"
#include "Peer.h"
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
    std::unique_ptr<Library> library_;
    QStringList toasts_;
    QJsonArray stickers_;
    // Replies that stand in for the usual ones, by method.
    QHash<QString, QJsonObject> instead_;

    static QJsonObject account(const char *protocol, const char *state, const char *id = "a") { return {{"id", id}, {"label", id}, {"protocol", protocol}, {"state", QJsonObject{{"state", state}}}}; }
    static QJsonObject sticker(const char *id, const QJsonArray &networks) { return {{"id", id}, {"path", QStringLiteral("/stickers/%1.webp").arg(QLatin1String(id))}, {"networks", networks}}; }
    static QJsonObject status(bool enabled, bool running, int copied, int pending)
    {
        return {{"enabled", enabled}, {"running", running}, {"copied", copied}, {"pending", QJsonArray{QJsonObject{{"network", "telegram"}, {"count", pending}}}}, {"failed", 0}};
    }
    void load(const QJsonArray &stickers)
    {
        stickers_ = stickers;
        QSignalSpy changed(library_.get(), &Library::changed);
        library_->ensureLoaded();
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
        stickers_ = {};
        peer_ = std::make_unique<Peer>();
        peer_->answer = [this](const QString &method, const QJsonObject &) -> QJsonObject {
            if (instead_.contains(method))
                return instead_[method];
            if (method == "list_stickers")
                return {{"reply", "stickers"}, {"stickers", stickers_}};
            if (method.contains("sticker_sync"))
                return {{"reply", "sticker_sync"}, {"status", status(false, false, 0, 0)}};
            return {{"reply", "ok"}};
        };
        link_ = std::make_unique<Link>();
        accounts_ = std::make_unique<Accounts>(link_.get());
        library_ = std::make_unique<Library>(link_.get(), accounts_.get());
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
        QVERIFY(library_->addTo({"native"}, "telegram"));
        QTest::qWait(30);
        QCOMPARE(askedFor("file_sticker"), QStringList{});
        QCOMPARE(toasts_, QStringList{});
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

    void takingTheCopiesBackIsToldFromMakingThem()
    {
        const QString copying = textWith("Copying… {} left", "4"), removing = textWith("Removing the copies… {} left", "3");
        report(status(true, true, 3, 4));
        QCOMPARE(library_->syncText(), copying);
        // Nothing can be taken back while it works.
        QCOMPARE(library_->syncCopies(), 0);

        // The switch was turned off here: it finishes the copy it was making.
        instead_["set_sticker_sync"] = {{"reply", "sticker_sync"}, {"status", status(false, true, 3, 4)}};
        library_->setSync(false);
        QTRY_VERIFY(!library_->syncOn());
        QCOMPARE(library_->syncText(), copying);
        report(status(false, false, 3, 4));
        QCOMPARE(library_->syncText(), textWith("Missing: {}", "Telegram 4"));
        QCOMPARE(library_->syncCopies(), 3);

        // Taking them back switches the sync off and works on, also while it
        // waits its turn.
        instead_["undo_sticker_sync"] = {{"reply", "sticker_sync"}, {"status", status(false, true, 3, 4)}};
        library_->undoSync();
        QTRY_COMPARE(library_->syncText(), removing);
        QCOMPARE(library_->syncCopies(), 0);
        report(status(false, true, 1, 6));
        QCOMPARE(library_->syncText(), textWith("Removing the copies… {} left", "1"));
        report(status(false, false, 0, 0));
        QCOMPARE(library_->syncText(), text("Every network already has every sticker"));

        // Taken back while the copy under way still had to end.
        report(status(true, true, 3, 4));
        library_->setSync(false);
        QTRY_VERIFY(!library_->syncOn());
        library_->undoSync();
        QCOMPARE(library_->syncText(), removing);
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
        QCOMPARE(panel.source(), "whatsapp");
        QVERIFY(panel.sources().isEmpty());
        // Now there are sources to tell apart, and the panel shows them all
        // instead of hiding the new ones.
        load({sticker("native", {"whatsapp"}), sticker("imported", {})});
        QCOMPARE(panel.source(), "all");
        QCOMPARE(panel.sources().size(), 3);
        QCOMPARE(panel.shown().size(), 2);
        // The one the user chose stays, also when it is where the panel is.
        panel.setSource("whatsapp");
        load({sticker("native", {"whatsapp"}), sticker("imported", {}), sticker("more", {})});
        QCOMPARE(panel.source(), "whatsapp");
        panel.setSource("own");
        QCOMPARE(panel.shown().size(), 2);
        // Until it is gone.
        load({sticker("native", {"whatsapp"})});
        QCOMPARE(panel.source(), "whatsapp");
        load({sticker("native", {"whatsapp"}), sticker("imported", {})});
        QCOMPARE(panel.source(), "all");
    }

    void thePanelOpensOnEmojiWithoutStickers()
    {
        accounts_->replace({account("whatsapp", "online"), account("signal", "online")});
        load({});
        StickerView panel;
        QCOMPARE(panel.tabs().first().toMap()["id"].toString(), "emoji");
        QCOMPARE(panel.tab(), "emoji");
        // Only for as long as there are none.
        StickerView searched;
        searched.setQuery("gato");
        load({sticker("one", {"whatsapp"})});
        QCOMPARE(panel.tab(), "everything");
        // Unless one is looked for there, also once that is over.
        QCOMPARE(searched.tab(), "emoji");
        searched.setQuery("");
        QCOMPARE(searched.tab(), "emoji");
        // Or they are what the user wants.
        panel.setTab("emoji");
        load({sticker("one", {"whatsapp"}), sticker("two", {"whatsapp"})});
        QCOMPARE(panel.tab(), "emoji");
        // Of a network there are its stickers.
        panel.setSource(panel.source());
        QCOMPARE(panel.tab(), "everything");
        QCOMPARE(panel.shown().size(), 2);

        StickerView manager;
        manager.setManaging(true);
        QCOMPARE(manager.tab(), "everything");
        QCOMPARE(manager.tabs().first().toMap()["id"].toString(), "recent");
    }
};

CONFLUENCE_TEST(LibraryTest, "library")
#include "library.moc"
