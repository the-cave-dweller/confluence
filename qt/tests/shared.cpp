// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#include "Found.h"
#include "Gallery.h"
#include "MediaList.h"
#include "Stage.h"
#include "Tests.h"

#include <QTemporaryDir>

// What is asked of the daemon beyond the loaded messages: the media of a
// conversation, and what is looked for in it.
class SharedTest : public QObject
{
    Q_OBJECT
    std::unique_ptr<Stage> stage_;
    // Oldest first.
    QList<QJsonObject> store_;

    static QJsonObject media(const QString &id, const char *kind, qint64 time, QJsonObject content = {})
    {
        content["type"] = "media";
        content["kind"] = kind;
        return {{"account", "a"}, {"chat", "ana"}, {"id", id}, {"ts", time}, {"sender_name", "Ana"}, {"content", content}};
    }
    static QJsonObject words(const QString &id, const QString &body, qint64 time)
    {
        return {{"account", "a"}, {"chat", "ana"}, {"id", id}, {"ts", time}, {"sender_name", "Ana"}, {"content", QJsonObject{{"type", "text"}, {"body", body}}}};
    }
    static QJsonObject reported(const QJsonArray &messages) { return {{"event", "messages"}, {"account", "a"}, {"chat", "ana"}, {"messages", messages}}; }
    static QJsonObject removed(const char *id) { return {{"event", "message_removed"}, {"account", "a"}, {"chat", "ana"}, {"message", id}}; }

    // As the daemon answers: newest first, before a message.
    QJsonObject answer(const QString &method, const QJsonObject &request) const
    {
        QJsonArray out;
        bool more = false;
        if (method == "get_messages") {
            qsizetype end = store_.size();
            while (!request["before"].isNull() && end > 0 && store_[end - 1]["ts"].toInteger() >= request["before"].toInteger())
                --end;
            const qsizetype from = std::max<qsizetype>(0, end - request["limit"].toInt());
            for (qsizetype i = from; i < end; ++i)
                out.append(store_[i]);
            return {{"reply", "messages"}, {"messages", out}, {"more", from > 0}};
        }
        if (method != "list_media" && method != "search_messages")
            return {{"reply", "messages"}, {"messages", out}, {"more", false}};
        const auto place = [](qint64 time, const QString &id) { return std::pair(time, id); };
        for (qsizetype i = store_.size(); i-- > 0;) {
            const QJsonObject &one = store_[i];
            if (!request["before"].isNull() && place(one["ts"].toInteger(), one["id"].toString()) >= place(request["before"].toInteger(), request["before_id"].toString()))
                continue;
            const bool wanted = method == "list_media" ? request["kinds"].toArray().contains(one["content"]["kind"])
                                                       : one["content"]["body"].toString().contains(request["query"].toString(), Qt::CaseInsensitive);
            if (!wanted)
                continue;
            if (out.size() == request["limit"].toInt()) {
                more = true;
                break;
            }
            out.append(one);
        }
        return {{"reply", "messages"}, {"messages", out}, {"more", more}};
    }
    void start(const QStringList &features = {"transfers", "search"})
    {
        stage_ = std::make_unique<Stage>(features);
        stage_->peer.answer = [this](const QString &method, const QJsonObject &request) { return answer(method, request); };
        stage_->open();
    }
    static QStringList idsOf(const QAbstractItemModel &model, int role = Conversation::IdRole)
    {
        QStringList out;
        for (int row = 0; row < model.rowCount(); ++row)
            out.append(model.index(row, 0).data(role).toString());
        return out;
    }

private Q_SLOTS:
    void init() { store_.clear(); }
    void cleanup() { stage_.reset(); }

    void whatIsReportedGoesToItsPlaceNewestFirst()
    {
        using Change = MediaList::Change;
        const QList<Conversation::Item> list{Conversation::itemOf(media("c", "image", 3000)), Conversation::itemOf(media("a", "image", 1000))};
        const auto change = [&list](const char *id, qint64 time, bool belongs = true, bool ended = true, const char *replaces = "") {
            QJsonObject one = media(id, "image", time);
            if (*replaces)
                one["replaces"] = replaces;
            return MediaList::change(list, one, belongs, ended);
        };
        QCOMPARE(change("d", 4000), (Change{Change::Insert, 0}));
        QCOMPARE(change("b", 2000), (Change{Change::Insert, 1}));
        QCOMPARE(change("c", 3000), (Change{Change::Replace, 0}));
        QCOMPARE(change("$sent", 3100, true, true, "c"), (Change{Change::Replace, 0}));
        QCOMPARE(change("a", 1000, false), (Change{Change::Remove, 1}));
        QCOMPARE(change("x", 2000, false), Change{});
        // One from before them comes with its page, unless there is none.
        QCOMPARE(change("z", 500, true, false), Change{});
        QCOMPARE(change("z", 500, true, true), (Change{Change::Insert, 2}));
    }

    void everyKindOfMediaButStickersHasItsTab()
    {
        for (const char *kind : {"image", "video", "file", "voice", "audio", "sticker"})
            store_.append(media(kind, kind, 1000 * (store_.size() + 1)));
        start();
        Shared shared(&stage_->link, &stage_->chat);
        const auto lists = {shared.looks(), shared.files(), shared.sounds()};
        QCOMPARE(shared.looks()->rowCount(), 0);
        shared.open();
        for (MediaList *list : lists)
            list->more();
        QTRY_COMPARE(idsOf(*shared.looks()), QStringList({"video", "image"}));
        QTRY_COMPARE(idsOf(*shared.files()), QStringList({"file"}));
        QTRY_COMPARE(idsOf(*shared.sounds()), QStringList({"audio", "voice"}));
        // The sound after one, in the order they were sent.
        QCOMPARE(shared.sounds()->since("voice").size(), 2);
        QCOMPARE(shared.sounds()->since("voice").last()["id"], "audio");
        shared.close();
        for (MediaList *list : lists)
            QCOMPARE(list->rowCount(), 0);
    }

    void onlyAMessageWithARealLinkIsAmongTheLinks()
    {
        const auto has = [](const QString &body) { return MediaList::belongs({}, words("w", body, 1)); };
        QVERIFY(has("Look: https://example.org/a."));
        for (const char *body : {"", "What is http?", "www.example.org"})
            QVERIFY2(!has(body), body);
        QCOMPARE(MediaList::linksOf(words("w", "https://a.example, https://b.example and https://a.example", 1)), QStringList({"https://a.example", "https://b.example"}));
        const QJsonObject picture = media("p", "image", 1, {{"caption", "From http://c.example"}});
        QCOMPARE(MediaList::linksOf(picture), QStringList{"http://c.example"});
        QVERIFY(MediaList::belongs({}, picture) && MediaList::belongs({"image"}, picture) && !MediaList::belongs({"file"}, picture));
        QVERIFY(!MediaList::belongs({}, {{"id", "d"}, {"content", QJsonObject{{"type", "deleted"}}}}));
    }

    // What is found for them may have none: then the next page is asked for.
    void theLinksAreLookedForUntilThereIsOne()
    {
        store_.append(words("first", "See https://example.org/first", 1));
        for (int i = 0; i < 40; ++i)
            store_.append(words(QStringLiteral("w%1").arg(i, 2, 10, QLatin1Char('0')), "What is http?", 1000 + i));
        start();
        Shared shared(&stage_->link, &stage_->chat);
        shared.open();
        shared.links()->more();
        QTRY_COMPARE(idsOf(*shared.links()), QStringList{"first"});
        const QList<QJsonObject> asked = stage_->peer.asked("search_messages");
        QCOMPARE(asked.size(), 2);
        QCOMPARE(asked.first()["query"], "http");
        QCOMPARE(asked.last()["before_id"], "w10");
        const auto said = [&](int role) { return shared.links()->index(0).data(role); };
        QCOMPARE(said(MediaList::LinksRole), QStringList{"https://example.org/first"});
        QCOMPARE(said(MediaList::BesidesRole), "See https://example.org/first");
        // One that says nothing else, and one that has no link any more.
        stage_->peer.say(reported({words("next", " https://example.org/next https://example.org/other\n", 9000), words("none", "http", 9001)}));
        QTRY_COMPARE(idsOf(*shared.links()), QStringList({"next", "first"}));
        QCOMPARE(said(MediaList::BesidesRole), QString());
        stage_->peer.say(reported({words("next", "Never mind", 9000)}));
        QTRY_COMPARE(idsOf(*shared.links()), QStringList{"first"});
        shared.close();
        QCOMPARE(shared.links()->rowCount(), 0);
    }

    void aPageOfSixtyFollowsAnother()
    {
        // Many of one time.
        for (int i = 0; i < 130; ++i)
            store_.append(media(QStringLiteral("p%1").arg(i, 3, 10, QLatin1Char('0')), "image", 1000 + i / 50));
        start();
        MediaList list(&stage_->link, &stage_->chat, {"image", "video"});
        QSignalSpy paged(&list, &MediaList::paged);
        list.start();
        QVERIFY(!list.empty());
        list.more();
        // Not twice at once.
        list.more();
        QVERIFY(paged.wait());
        QCOMPARE(list.rowCount(), 60);
        QCOMPARE(stage_->peer.asked("list_media").size(), 1);
        QVERIFY(stage_->peer.asked("list_media").first()["before"].isNull());
        // One that is reported now, and one that was deleted.
        stage_->peer.say(reported({media("new", "image", 9000), words("text", "p", 9100)}));
        QTRY_COMPARE(list.rowCount(), 61);
        stage_->peer.say(removed("p129"));
        QTRY_COMPARE(list.rowCount(), 60);
        for (int pages = 0; pages < 2; ++pages) {
            list.more();
            QVERIFY(paged.wait());
        }
        QStringList all = idsOf(list);
        QCOMPARE(all.takeFirst(), "new");
        QCOMPARE(all.size(), 129);
        QCOMPARE(all.last(), "p000");
        QVERIFY(std::is_sorted(all.rbegin(), all.rend()));
        // That was the last one.
        list.more();
        QTest::qWait(30);
        QCOMPARE(stage_->peer.asked("list_media").size(), 3);
        // What was asked for before it was closed does not come in.
        list.start();
        list.more();
        list.stop();
        QTest::qWait(50);
        QCOMPARE(list.rowCount(), 0);
        QVERIFY(list.empty());
    }

    // The daemon goes by the ids of those of one time, and the network by a
    // number: a page can have ones that belong among those of the page before.
    void picturesOfOneTimeAreInTheOrderOfTheirNetwork()
    {
        for (int i = 0; i < 64; ++i) {
            QJsonObject one = media(QStringLiteral("p%1").arg(i, 3, 10, QLatin1Char('0')), "image", 1000);
            // The first and the last by their ids stand side by side.
            one["order"] = i < 32 ? 2 * i : 2 * (63 - i) + 1;
            store_.append(one);
        }
        start();
        MediaList list(&stage_->link, &stage_->chat, {"image"});
        QSignalSpy paged(&list, &MediaList::paged);
        list.start();
        list.more();
        QVERIFY(paged.wait());
        list.more();
        QVERIFY(paged.wait());
        QCOMPARE(list.rowCount(), 64);
        for (int row = 0; row < list.rowCount(); ++row)
            QCOMPARE(list.items()[row].place.order, 63 - row);
        QCOMPARE(idsOf(list).mid(60), QStringList({"p062", "p001", "p063", "p000"}));
    }

    void anOlderDaemonHasNone()
    {
        store_ = {media("p", "image", 1000)};
        start({"transfers"});
        MediaList list(&stage_->link, &stage_->chat, {"image"});
        list.start();
        list.more();
        QTest::qWait(30);
        QVERIFY(list.empty());
        QCOMPARE(stage_->peer.asked("list_media").size(), 0);
    }

    void aFileOpensWhenItComes()
    {
        const QTemporaryDir cache;
        QFile file(cache.filePath("plan.pdf"));
        QVERIFY(file.open(QIODevice::WriteOnly) && file.write("x") == 1);
        file.close();
        store_ = {media("doc", "file", 1000)};
        start();
        MediaList list(&stage_->link, &stage_->chat, {"file"});
        QSignalSpy wanted(&stage_->chat, &Conversation::fileWanted);
        list.start();
        list.more();
        QTRY_COMPARE(list.rowCount(), 1);
        list.touch("doc");
        QTRY_COMPARE(stage_->peer.asked("fetch_media").size(), 1);
        QCOMPARE(wanted.size(), 0);
        stage_->peer.say(reported({media("doc", "file", 1000, {{"path", file.fileName()}})}));
        QTRY_COMPARE(wanted, QList<QVariantList>({{file.fileName(), true}}));
        list.touch("doc");
        QTRY_COMPARE(wanted.size(), 2);
        // Its file is deleted, and it can be asked for once more.
        QFile::remove(file.fileName());
        stage_->peer.say({{"event", "media_removed"}});
        QTRY_COMPARE(list.index(0).data(Conversation::ViewRole).toString(), "remote");
    }

    // The viewer goes on beyond the messages that are loaded.
    void theViewerGoesOnBeforeTheLoadedMessages()
    {
        for (int i = 0; i < 100; ++i)
            store_.append(i % 10 ? words(QStringLiteral("w%1").arg(i), "words", 1000 * i) : media(QStringLiteral("p%1").arg(i), "image", 1000 * i));
        start();
        Gallery gallery(&stage_->link, &stage_->chat);
        QCOMPARE(gallery.open("p90"), 0);
        QCOMPARE(gallery.rowCount(), 4);
        // Not before the user gets near the end.
        QTest::qWait(30);
        QCOMPARE(stage_->peer.asked("list_media").size(), 0);
        gallery.setShown("p80");
        gallery.setShown("p70");
        QTRY_COMPARE(gallery.rowCount(), 10);
        QCOMPARE(gallery.messageAt(9), "p0");
        const QJsonObject asked = stage_->peer.asked("list_media").first();
        QCOMPARE(asked["before_id"], "p60");
        gallery.setShown("p10");
        gallery.setShown("p0");
        QTest::qWait(30);
        QCOMPARE(gallery.rowCount(), 10);
        // One that was deleted and is not on show goes.
        store_.removeAt(30);
        stage_->peer.say(removed("p30"));
        QTRY_COMPARE(gallery.rowOf("p30"), -1);
        // When the messages they come before are loaded they are the same ones.
        stage_->chat.loadOlder(true);
        QTRY_VERIFY(stage_->chat.rowCount() > 40);
        QTRY_VERIFY(!stage_->chat.loading());
        QCOMPARE(gallery.rowCount(), 9);
        gallery.close();
        QCOMPARE(gallery.rowCount(), 0);
    }

    void thePagesOfAListAreThoseOfTheList()
    {
        for (int i = 0; i < 70; ++i)
            store_.append(media(QStringLiteral("p%1").arg(i), "image", 1000 * i));
        start();
        MediaList list(&stage_->link, &stage_->chat, {"image"});
        list.start();
        list.more();
        QTRY_COMPARE(list.rowCount(), 60);
        Gallery gallery(&stage_->link, &stage_->chat);
        QCOMPARE(gallery.open("p69", &list), 0);
        QCOMPARE(gallery.rowCount(), 60);
        gallery.setShown("p11");
        gallery.setShown("p10");
        QTRY_COMPARE(gallery.rowCount(), 70);
        QCOMPARE(gallery.menuOf("p0")["message"], "p0");
        gallery.close();
        // The list goes on without the viewer.
        QCOMPARE(list.rowCount(), 70);
        QCOMPARE(gallery.open("p69"), 0);
        QCOMPARE(gallery.rowCount(), 40);
    }

    // One of the user's own leaves while it is looked at.
    void aPageThatIsSentGetsItsNewName()
    {
        QJsonObject own = media("local-1", "image", 5000);
        own["outgoing"] = true;
        store_ = {media("p", "image", 1000), own};
        start();
        Gallery gallery(&stage_->link, &stage_->chat);
        QCOMPARE(gallery.open("local-1"), 0);
        QSignalSpy gone(&gallery, &Gallery::rowsRemoved);
        own["id"] = "$sent";
        own["replaces"] = "local-1";
        stage_->peer.say(reported({own}));
        stage_->peer.say(removed("local-1"));
        QTRY_COMPARE(gallery.shown(), "$sent");
        // Its menu may have been open since before.
        QCOMPARE(gallery.menuOf("local-1")["message"], "$sent");
        QCOMPARE(gallery.menuOf(""), QVariantMap());
        QTest::qWait(30);
        QCOMPARE(gallery.rowCount(), 2);
        QCOMPARE(gone.size(), 0);
    }

    // One of the user's own is found before it has left.
    void whatWasFoundGetsItsNewName()
    {
        QJsonObject own = words("local-1", "the sea", 5000);
        own["outgoing"] = true;
        store_ = {words("w", "the sea", 1000), own};
        start();
        Found::waitMs = 10;
        Found found(&stage_->link, &stage_->chat);
        found.setQuery("sea");
        QTRY_COMPARE(idsOf(found, Found::MessageRole), QStringList({"local-1", "w"}));
        own["id"] = "$sent";
        own["replaces"] = "local-1";
        stage_->peer.say(reported({own}));
        stage_->peer.say(removed("local-1"));
        QTRY_COMPARE(idsOf(found, Found::MessageRole), QStringList({"$sent", "w"}));
        QTest::qWait(30);
        QCOMPARE(found.rowCount(), 2);
        Found::waitMs = 250;
    }

    // The search goes on, and does not end as when the conversation is left.
    void whatWasFoundInARenamedChatIsLookedForAgain()
    {
        store_ = {words("w", "the sea", 1000)};
        start();
        Found::waitMs = 10;
        Found found(&stage_->link, &stage_->chat);
        found.setQuery("sea");
        QTRY_COMPARE(idsOf(found, Found::MessageRole), QStringList{"w"});
        store_[0]["id"] = "gw";
        store_[0]["chat"] = "otto";
        stage_->peer.say({{"event", "chat_renamed"}, {"account", "a"}, {"old", "ana"}, {"chat", Stage::chatOf("otto")}});
        QTRY_COMPARE(idsOf(found, Found::MessageRole), QStringList{"gw"});
        QCOMPARE(found.query(), "sea");
        QCOMPARE(stage_->peer.asked("search_messages").last()["chat"].toString(), "otto");
        stage_->open("bea");
        QCOMPARE(found.query(), "");
        QCOMPARE(found.rowCount(), 0);
        Found::waitMs = 250;
    }

    void aLineShowsTheMatchWhereverItIs()
    {
        const Excerpt first = Excerpt::of("The sea is\ncalm", "SEA");
        QCOMPARE(first, (Excerpt{"The sea is calm", 4, 3}));
        const Excerpt far = Excerpt::of("one two three four five six seven eight nine ten", "nine");
        QCOMPARE(far.line, "…five six seven eight nine ten");
        QCOMPARE(far.line.mid(far.from, far.length), "nine");
        // Words that were written over two lines are found as one.
        QCOMPARE(Excerpt::of("calm\n  sea", "calm sea").from, 0);
        const Excerpt accent = Excerpt::of("La canción", "CANCIÓN");
        QCOMPARE(accent.line.mid(accent.from, accent.length), "canción");
        const Excerpt sign = Excerpt::of(QString("😀").repeated(20) + "sea", "sea");
        QCOMPARE(sign.line, "…" + QString("😀").repeated(12) + "sea");
    }

    void aTextWithoutTheMatchIsShownFromItsStart()
    {
        QCOMPARE(Excerpt::of("The sea", "none"), (Excerpt{"The sea", -1, 0}));
        QCOMPARE(Excerpt::of("The sea", ""), (Excerpt{"The sea", -1, 0}));
    }

    void whatIsWrittenIsNoMarkup()
    {
        QCOMPARE(Excerpt::of("<b>1 < 2</b> & sea", "< 2").styled(), "&lt;b&gt;1 <b>&lt; 2</b>&lt;/b&gt; &amp; sea");
        QCOMPARE(Excerpt::of("<i>x</i>", "none").styled(), "&lt;i&gt;x&lt;/i&gt;");
    }

    void wordsAreLookedForPageByPage()
    {
        for (int i = 0; i < 100; ++i)
            store_.append(words(QStringLiteral("w%1").arg(i, 2, 10, QLatin1Char('0')), i % 2 ? "the sea" : "the land", 1000 * i));
        start();
        Found::waitMs = 10;
        Found found(&stage_->link, &stage_->chat);
        QSignalSpy paged(&found, &Found::paged);
        found.setQuery("la");
        found.setQuery("sea ");
        QVERIFY(found.loading() && !found.nothing());
        QVERIFY(paged.wait());
        // Only what was written in the end.
        QCOMPARE(stage_->peer.asked("search_messages").size(), 1);
        QCOMPARE(found.rowCount(), 30);
        QCOMPARE(found.index(0).data(Found::MessageRole).toString(), "w99");
        QCOMPARE(found.index(0).data(Found::TextRole).toString(), "the <b>sea</b>");
        found.more();
        QVERIFY(paged.wait());
        QCOMPARE(found.rowCount(), 50);
        QCOMPARE(stage_->peer.asked("search_messages").last()["before_id"], "w41");
        stage_->peer.say(removed("w99"));
        QTRY_COMPARE(found.rowCount(), 49);
        // One that was deleted for everyone stays as a line of the conversation,
        // but says nothing of what is looked for any more.
        QJsonObject deleted = words("w97", "", 97000);
        deleted["content"] = QJsonObject{{"type", "deleted"}};
        stage_->peer.say(reported({deleted}));
        QTRY_COMPARE(found.rowCount(), 48);
        QCOMPARE(found.index(0).data(Found::MessageRole).toString(), "w95");
        // One that was changed says what it says now; others stay out.
        stage_->peer.say(reported({words("w95", "the deep sea", 95000), words("new", "the sea", 200000)}));
        QTRY_COMPARE(found.index(0).data(Found::TextRole).toString(), "the deep <b>sea</b>");
        QCOMPARE(found.rowCount(), 48);
        found.setQuery("nowhere");
        QCOMPARE(found.rowCount(), 0);
        QTRY_VERIFY(found.nothing());
        // Nothing is looked for without a word.
        found.setQuery("");
        QVERIFY(!found.nothing() && !found.loading());
        found.setQuery("sea");
        stage_->open("other");
        QCOMPARE(found.query(), "");
        Found::waitMs = 250;
    }
};

CONFLUENCE_TEST(SharedTest, "shared")
#include "shared.moc"
