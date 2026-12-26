// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#include "Storage.h"

#include "Accounts.h"
#include "Link.h"
#include "Media.h"
#include "Paths.h"
#include "Peer.h"
#include "Tests.h"
#include "Texts.h"

#include <QSignalSpy>
#include <QTemporaryFile>
#include <numeric>

// What the files take, and clearing them.
class StorageTest : public QObject
{
    Q_OBJECT
    struct Program {
        Link link;
        Accounts accounts{&link};
        ChatList chats{&link, &accounts};
        Storage storage{&link, &accounts, &chats};
    };
    static constexpr qint64 FREE = 48'000'000'000;
    std::unique_ptr<Peer> peer_;
    std::unique_ptr<Program> p_;
    // The answers to each method, the last one for good.
    QHash<QString, QList<QJsonObject>> answers_;

    static QJsonObject item(const char *kind, int files, qint64 bytes, bool clearable = true) { return {{"class", kind}, {"files", files}, {"bytes", bytes}, {"clearable", clearable}}; }
    static QJsonObject chat(const char *id, qint64 bytes) { return {{"account", "a"}, {"chat", id}, {"files", 2}, {"bytes", bytes}}; }
    static QJsonObject told(const QJsonArray &items, const QJsonArray &chats = {}, qint64 freed = 0)
    {
        return {{"reply", "storage"}, {"usage", QJsonObject{{"items", items}, {"free", FREE}, {"chats", chats}}}, {"freed", freed}};
    }
    static QJsonObject message(const char *id, const QString &path, int ts = 1) { return {{"account", "a"}, {"chat", "ana"}, {"id", id}, {"ts", ts}, {"content", QJsonObject{{"type", "media"}, {"path", path}}}}; }
    // Downloaded, as far as anyone can tell.
    static QString ours(const QString &name)
    {
        const QString folder = paths::cacheDir() + "/media/a";
        QDir().mkpath(folder);
        QFile file(folder + '/' + name);
        return file.open(QFile::WriteOnly) ? file.fileName() : QString();
    }
    static QStringList kinds(const QList<QJsonObject> &rows)
    {
        QStringList out;
        for (const QJsonObject &row : rows)
            out.append(row["class"].toString());
        return out;
    }
    void start(const QStringList &features = {"settings", "storage", "search"})
    {
        peer_->hello["features"] = QJsonArray::fromStringList(features);
        QSignalSpy greeted(&p_->link, &Link::greeted);
        p_->link.start();
        QVERIFY(greeted.wait());
    }

private Q_SLOTS:
    void init()
    {
        answers_ = {{"storage_usage", {told({item("images", 2, 3000)}, {chat("ana", 2000), chat("bea", 1000)})}}};
        peer_ = std::make_unique<Peer>();
        peer_->answer = [this](const QString &method, const QJsonObject &) {
            QList<QJsonObject> &its = answers_[method];
            return its.isEmpty() ? QJsonObject{{"reply", "ok"}} : its.size() == 1 ? its.first() : its.takeFirst();
        };
        p_ = std::make_unique<Program>();
    }

    void cleanup()
    {
        p_.reset();
        peer_.reset();
    }

    void usageRowsSkipEmptyClassesAndOrderThem()
    {
        const QJsonObject usage{{"items", QJsonArray{item("history", 1, 70, false), item("images", 3, 10), item("videos", 0, 0), item("files", 1, 20), item("library", 0, 0, false)}}};
        QCOMPARE(kinds(usage::rows(usage)), QStringList({"images", "files", "history"}));
        QCOMPARE(kinds(usage::clearable(usage)), QStringList({"images", "files"}));
        QCOMPARE(usage::taken(usage), media::sizeText(100));
        QCOMPARE(usage::className("voice"), text("Voice messages and audio"));
        // One of a newer daemon.
        QCOMPARE(usage::className("holograms"), text("Other files"));
        QCOMPARE(usage::freedText(0), text("Nothing to clear"));
        QCOMPARE(usage::freedText(1000), textWith("Freed {}", media::sizeText(1000)));
    }

    void everyPartOfTheBarIsSeen()
    {
        const QList<qreal> widths = usage::widths({1, 1'000'000'000, 0}, 300);
        QCOMPARE(widths.size(), 3);
        for (const qreal width : widths)
            QVERIFY(width >= 3);
        QCOMPARE(std::accumulate(widths.begin(), widths.end(), qreal(0)), 300.0);
        QVERIFY(usage::widths({}, 300).isEmpty());
        // Not laid out yet.
        for (const qreal width : usage::widths({1, 2}, 0))
            QCOMPARE(width, 0.0);
    }

    void itIsAskedOnlyWhileSomeoneLooks()
    {
        start();
        peer_->say({{"event", "media_removed"}, {"account", "a"}, {"chat", "ana"}, {"message", "m"}});
        QTest::qWait(30);
        QCOMPARE(peer_->asked("storage_usage").size(), 0);
        QVERIFY(!p_->storage.known());
        p_->storage.setWatched(true);
        QTRY_VERIFY(p_->storage.known());
        QCOMPARE(p_->storage.items().size(), 1);
        QCOMPARE(p_->storage.free(), media::sizeText(FREE));
        QCOMPARE(p_->storage.property("conversations").toStringList(), QStringList({"a\nana", "a\nbea"}));
        // Many leave at once; two questions do, however many they are.
        const auto before = peer_->asked("storage_usage").size();
        for (int i = 0; i < 20; ++i)
            peer_->say({{"event", "media_removed"}, {"account", "a"}, {"chat", "ana"}, {"message", QString::number(i)}});
        QTRY_VERIFY(peer_->asked("storage_usage").size() > before);
        QTest::qWait(50);
        QVERIFY(peer_->asked("storage_usage").size() - before < 20);
        p_->storage.setWatched(false);
        const auto last = peer_->asked("storage_usage").size();
        peer_->say({{"event", "media_removed"}, {"account", "a"}, {"chat", "ana"}, {"message", "m"}});
        QTest::qWait(30);
        QCOMPARE(peer_->asked("storage_usage").size(), last);
        // It goes with the daemon.
        peer_->leave();
        QTRY_VERIFY(!p_->storage.known());
        QVERIFY(p_->storage.property("conversations").toStringList().isEmpty());
    }

    void aDaemonThatKeepsNoneIsNotAsked()
    {
        start({"settings"});
        p_->storage.setWatched(true);
        QTest::qWait(30);
        QCOMPARE(peer_->asked("storage_usage").size(), 0);
    }

    void clearRequestFromTheDialog()
    {
        start();
        answers_["clear_storage"] = {told({item("images", 1, 500)}, {}, 2500)};
        QSignalSpy toasts(&p_->storage, &Storage::toast);
        p_->storage.clear({"images", "voice"}, 30);
        QTRY_COMPARE(toasts.size(), 1);
        QCOMPARE(peer_->asked("clear_storage").first(), (QJsonObject{{"method", "clear_storage"}, {"classes", QJsonArray{"images", "voice"}}, {"older_than_days", 30}, {"account", QJsonValue::Null}}));
        QCOMPARE(toasts.first().first().toString(), usage::freedText(2500));
        // What is left came with the answer.
        QCOMPARE(p_->storage.items().first().toMap()["size"].toString(), media::sizeText(500));
        QCOMPARE(peer_->asked("storage_usage").size(), 0);
        answers_["clear_storage"] = {{{"reply", "error"}, {"message", "no"}}};
        p_->storage.clear({"images"}, 0);
        QTRY_COMPARE(toasts.size(), 2);
        QCOMPARE(toasts.last().first().toString(), text("Could not free the space"));
        QVERIFY(p_->storage.known());
    }

    void aConversationCanKeepItsFiles()
    {
        start();
        p_->storage.setWatched(true);
        QTRY_VERIFY(p_->storage.known());
        QCOMPARE(p_->storage.about()["a\nana"].toMap()["name"].toString(), "ana");
        QCOMPARE(p_->storage.about()["a\nana"].toMap()["keep"], QVariant(false));
        p_->storage.keep("a", "ana", true);
        QTRY_COMPARE(peer_->asked("set_chat_keep_media").size(), 1);
        QCOMPARE(peer_->asked("set_chat_keep_media").first(), (QJsonObject{{"method", "set_chat_keep_media"}, {"account", "a"}, {"chat", "ana"}, {"keep", true}}));
        // It is told as a change of the chat.
        peer_->say({{"event", "chat"}, {"chat", QJsonObject{{"account", "a"}, {"id", "ana"}, {"name", "Ana"}, {"kind", "direct"}, {"keep_media", true}}}});
        QTRY_COMPARE(p_->storage.about()["a\nana"].toMap()["keep"], QVariant(true));
        QCOMPARE(p_->storage.about()["a\nana"].toMap()["name"].toString(), "Ana");
    }

    // Those the user sent from elsewhere on the device are not.
    void onlyTheFilesOfTheServiceAreDeleted()
    {
        p_->accounts.replace({QJsonObject{{"id", "a"}, {"protocol", "demo"}}});
        start();
        QTemporaryFile elsewhere;
        QVERIFY(elsewhere.open());
        answers_["list_media"] = {{{"reply", "messages"}, {"messages", QJsonArray{message("1", ours("one.jpg"), 9), message("2", elsewhere.fileName(), 8), message("3", "", 7)}}, {"more", true}},
            {{"reply", "messages"}, {"messages", QJsonArray{message("4", ours("four.pdf"), 5)}}, {"more", false}}};
        p_->storage.setWatched(true);
        QTRY_VERIFY(p_->storage.known());
        QVERIFY(p_->storage.about()["a\nana"].toMap()["removable"].toBool());
        answers_["storage_usage"] = {told({item("images", 1, 1000)}, {chat("bea", 1000)})};
        QSignalSpy toasts(&p_->storage, &Storage::toast);
        p_->storage.empty("a", "ana");
        QVERIFY(p_->storage.about()["a\nana"].toMap()["busy"].toBool());
        // Once is enough.
        p_->storage.empty("a", "ana");
        QTRY_COMPARE(toasts.size(), 1);
        QStringList dropped;
        for (const QJsonObject &one : peer_->asked("drop_media"))
            dropped.append(one["message"].toString());
        QCOMPARE(dropped, QStringList({"1", "4"}));
        const QList<QJsonObject> pages = peer_->asked("list_media");
        QCOMPARE(pages.size(), 2);
        QVERIFY(pages[0]["before"].isNull());
        QCOMPARE(pages[1]["before"].toInt(), 7);
        QCOMPARE(pages[1]["before_id"].toString(), "3");
        QCOMPARE(toasts.first().first().toString(), usage::freedText(2000));
        QCOMPARE(p_->storage.property("conversations").toStringList(), QStringList("a\nbea"));
    }

    void aFileThatCannotGoIsToldOf()
    {
        p_->accounts.replace({QJsonObject{{"id", "a"}, {"protocol", "demo"}}});
        start();
        answers_["list_media"] = {{{"reply", "messages"}, {"messages", QJsonArray{message("1", ours("one.jpg"))}}, {"more", false}}};
        answers_["drop_media"] = {{{"reply", "error"}, {"message", "it is being sent"}}};
        p_->storage.setWatched(true);
        QTRY_VERIFY(p_->storage.known());
        QSignalSpy toasts(&p_->storage, &Storage::toast);
        p_->storage.empty("a", "ana");
        QTRY_COMPARE(toasts.size(), 1);
        QCOMPARE(toasts.first().first().toString(), text("Could not delete the file"));
        QVERIFY(!p_->storage.about()["a\nana"].toMap()["busy"].toBool());
    }
};

CONFLUENCE_TEST(StorageTest, "storage")
#include "storage.moc"
