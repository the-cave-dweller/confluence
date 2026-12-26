// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#include "Drafts.h"

#include "Accounts.h"
#include "Audio.h"
#include "Calls.h"
#include "Conversation.h"
#include "Link.h"
#include "Peer.h"
#include "Tests.h"
#include "Texts.h"
#include "Transfers.h"

#include <QElapsedTimer>
#include <QSignalSpy>
#include <QTemporaryDir>

// What is left unsent in a chat, on this run and the next. The cases are those
// of the GTK interface, by the same names.
class DraftsTest : public QObject
{
    Q_OBJECT
    // The program, with a folder and a daemon that outlive it.
    struct Run {
        Peer peer;
        Link link;
        Accounts accounts{&link};
        ChatList chats{&link, &accounts};
        Transfers transfers{&link};
        Conversation chat{&link, &accounts, &chats, &transfers};
        Calls calls{&link};
        Recorder recorder{&chats, &chat, &calls};
        QString entry;
        explicit Run(const DraftsTest *test)
        {
            peer.answer = [test](const QString &method, const QJsonObject &request) { return test->answer(method, request); };
            QObject::connect(&chat, &Conversation::opened, &chat, [this] { entry = chat.draft(); });
            QObject::connect(&chat, &Conversation::returned, &chat, [this] { write(chat.restored(entry)); });
            QObject::connect(&chat, &Conversation::closed, &chat, [this] { entry = chat.draft(); });
            chat.keepDraftsIn(test->path());
            QSignalSpy greeted(&link, &Link::greeted);
            link.start();
            if (!greeted.wait())
                qFatal("nobody greeted");
            accounts.replace({QJsonObject{{"id", "a"}, {"protocol", "matrix"}, {"state", QJsonObject{{"state", "online"}}}}});
            QJsonArray all;
            for (const QString &id : test->chats_)
                all.append(chatOf(id));
            chats.replace(all);
        }
        void open(const QString &id)
        {
            chat.show(chatOf(id));
            QTRY_VERIFY(!chat.loading());
        }
        void write(const QString &text)
        {
            entry = text;
            chat.setDraft(text);
        }
        QString draftOf(const QString &id) const
        {
            for (int row = 0; row < chats.rowCount(); ++row)
                if (chats.index(row).data(ChatList::ChatRole).toString() == id)
                    return chats.index(row).data(ChatList::DraftRole).toString();
            return QStringLiteral("no such row");
        }
    };
    std::unique_ptr<QTemporaryDir> home_;
    std::unique_ptr<Run> run_;
    QList<QJsonObject> store_; // oldest first, the same in every chat
    QStringList chats_;

    static QJsonObject chatOf(const QString &id) { return {{"account", "a"}, {"id", id}, {"name", id}, {"kind", "direct"}}; }
    QString path() const { return home_->filePath("confluence/drafts-qt.json"); }
    static QJsonObject message(const QString &id, qint64 time, const char *chat = "ana")
    {
        return {{"account", "a"}, {"chat", chat}, {"id", id}, {"ts", time}, {"sender_name", "Ana"}, {"content", QJsonObject{{"type", "text"}, {"body", "text of " + id}}}};
    }
    QJsonObject answer(const QString &method, const QJsonObject &request) const
    {
        if (method != "get_messages" && method != "load_older")
            return {{"reply", "ok"}};
        QJsonArray out;
        qsizetype end = method == "load_older" ? 0 : store_.size();
        while (!request["before"].isNull() && end > 0 && store_[end - 1]["ts"].toInteger() >= request["before"].toInteger())
            --end;
        const qsizetype from = std::max<qsizetype>(0, end - request["limit"].toInt());
        for (qsizetype i = from; i < end; ++i) {
            QJsonObject one = store_[i];
            one["chat"] = request["chat"];
            out.append(one);
        }
        return {{"reply", "messages"}, {"messages", out}, {"more", from > 0}};
    }
    // Ends the program and starts it with these chats.
    void again(const QStringList &chats = {"ana", "luis", "marta"})
    {
        run_.reset();
        chats_ = chats;
        run_ = std::make_unique<Run>(this);
    }
    // Two ids of one chat, or two chats that are one now.
    void rename(const QString &old, const QString &now)
    {
        chats_.removeAll(old);
        chats_.removeAll(now);
        chats_.append(now);
        run_->peer.say({{"event", "chat_renamed"}, {"account", "a"}, {"old", old}, {"chat", chatOf(now)}});
        run_->peer.say({{"event", "chat_removed"}, {"account", "a"}, {"chat", old}});
        const QString none = "no such row";
        QTRY_VERIFY(run_->draftOf(old) == none && run_->draftOf(now) != none);
    }
    QByteArray written() const
    {
        QFile file(path());
        return file.open(QIODevice::ReadOnly) ? file.readAll() : QByteArray();
    }
    void put(const QByteArray &text) const
    {
        QDir().mkpath(QFileInfo(path()).path());
        QFile file(path());
        if (!file.open(QIODevice::WriteOnly | QIODevice::Truncate) || file.write(text) != text.size())
            qFatal("the test cannot write");
    }
    // A file as a recording leaves it.
    QJsonObject recorded(const QString &name) const
    {
        const QString file = home_->filePath(name);
        QFile sound(file);
        if (!sound.open(QIODevice::WriteOnly) || sound.write("sound") != 5)
            qFatal("the test cannot write");
        return {{"path", file}, {"mime", "audio/ogg"}, {"duration_ms", 4200}};
    }
    QStringList chatsWith() const
    {
        QStringList out;
        for (const Kept &kept : DraftFile(path()).read())
            out.append(kept.chat.second);
        return out;
    }

private Q_SLOTS:
    void init()
    {
        home_ = std::make_unique<QTemporaryDir>();
        store_.clear();
        for (int i = 0; i < 100; ++i)
            store_.append(message(QStringLiteral("m%1").arg(i), i * 1000));
        again();
    }
    void cleanup()
    {
        run_.reset();
        home_.reset();
        Conversation::quietMs = 1'000;
    }

    void aDraftIsThereAgainWithWhatItAnswers()
    {
        QVERIFY(!QFile::exists(path()));
        run_->open("ana");
        run_->write("see you\nat 8");
        run_->chat.replyTo("m98");
        run_->open("luis");
        run_->write("later");
        // Without a word there is still what it answers.
        run_->open("marta");
        run_->chat.replyTo("m99");
        // Leaving a chat puts them in the file.
        run_->chat.close();
        QCOMPARE(chatsWith(), QStringList({"ana", "luis", "marta"}));
        QCOMPARE(run_->draftOf("ana"), "see you at 8");
        QCOMPARE(run_->draftOf("marta"), "");

        again();
        QCOMPARE(run_->draftOf("ana"), "see you at 8");
        run_->open("ana");
        QCOMPARE(run_->entry, "see you\nat 8");
        QCOMPARE(run_->chat.reply()["id"], "m98");
        QCOMPARE(run_->chat.reply()["what"], "text of m98");
        run_->open("luis");
        QCOMPARE(run_->entry, "later");
        QVERIFY(run_->chat.reply().isEmpty());
        run_->open("marta");
        QCOMPARE(run_->entry, "");
        QCOMPARE(run_->chat.reply()["id"], "m99");

        // Only the user reads it, and nothing is left beside it.
        const QDir folder = QFileInfo(path()).dir();
        QVERIFY(!(QFile::permissions(path()) & (QFile::ReadGroup | QFile::WriteGroup | QFile::ReadOther | QFile::WriteOther)));
        QCOMPARE(folder.entryList(QDir::Files | QDir::Hidden), QStringList{"drafts-qt.json"});
        // Without any there is no file.
        run_->chat.replyTo({});
        for (const char *id : {"ana", "luis"}) {
            run_->open(id);
            run_->write({});
            run_->chat.replyTo({});
        }
        run_->chat.close();
        QCOMPARE(folder.entryList(QDir::Files | QDir::Hidden), QStringList());
    }

    // A change to a message that was not finished, too.
    void aChangeGoesOnWhereItWas()
    {
        store_[99]["outgoing"] = true;
        run_->open("ana");
        run_->write("later");
        run_->chat.edit("m99");
        run_->write("changed");
        run_->chat.writeDrafts();
        // The list tells of what is to be sent, not of a change.
        QCOMPARE(run_->draftOf("ana"), "later");
        again();
        run_->open("ana");
        QVERIFY(run_->chat.editing());
        QCOMPARE(run_->entry, "changed");
    }

    // The connection comes and goes with the text in the entry.
    void aNewConnectionLeavesIt()
    {
        run_->open("ana");
        run_->write("half a");
        run_->chat.replyTo("m98");
        QSignalSpy greeted(&run_->link, &Link::greeted);
        run_->peer.drop();
        QTRY_COMPARE(greeted.size(), 1);
        run_->chat.reload();
        QTRY_VERIFY(!run_->chat.loading());
        QCOMPARE(run_->entry, "half a");
        QCOMPARE(run_->chat.reply()["id"], "m98");
    }

    void aMessageThatIsGoneLeavesTheText()
    {
        run_->open("ana");
        run_->write("see you");
        run_->chat.replyTo("m99");
        run_->open("luis");
        run_->write("later");
        // Further back than what a chat opens with.
        run_->chat.loadOlder(true);
        QTRY_VERIFY(!run_->chat.loading());
        run_->chat.replyTo("m30");
        run_->open("marta");
        run_->chat.replyTo("m98");
        run_->chat.close();

        // While the program is closed, two of them are deleted.
        store_.removeAt(99);
        store_[98]["content"] = QJsonObject{{"type", "deleted"}};
        again();
        run_->open("ana");
        QCOMPARE(run_->entry, "see you");
        QTRY_VERIFY(run_->chat.reply().isEmpty());
        run_->open("marta");
        QTRY_VERIFY(run_->chat.reply().isEmpty());
        // The one that is still there, wherever it is, stays.
        run_->open("luis");
        const auto asked = [this] { return run_->peer.asked("get_messages").last()["before"].toInteger(); };
        QTRY_COMPARE(asked(), 30'001);
        QTest::qWait(50);
        QCOMPARE(run_->chat.reply()["id"], "m30");
        store_.removeAt(30);
        again();
        run_->open("luis");
        QTRY_VERIFY(run_->chat.reply().isEmpty());
        QCOMPARE(run_->entry, "later");

        // The one on screen, now.
        run_->chat.replyTo("m97");
        run_->peer.say({{"event", "message_removed"}, {"account", "a"}, {"chat", "luis"}, {"message", "m97"}});
        QTRY_VERIFY(run_->chat.reply().isEmpty());
        QCOMPARE(run_->entry, "later");
        run_->chat.close();
        QCOMPARE(chatsWith(), QStringList({"ana", "luis"}));
    }

    void aDraftGoesWithItsChatAndStaysWithOneThatIsRenamed()
    {
        for (const char *id : {"ana", "luis", "marta"}) {
            run_->open(id);
            run_->write(id);
            run_->chat.replyTo("m99");
        }
        run_->chat.close();
        // The program was closed when one of them went.
        // An account without any chat may still be fetching them.
        again({});
        QTest::qWait(ChatList::goneMs + 50);
        run_->chat.writeDrafts();
        QCOMPARE(chatsWith(), QStringList({"ana", "luis", "marta"}));
        again({"ana", "luis"});
        QTest::qWait(ChatList::goneMs + 50);
        run_->chat.writeDrafts();
        QCOMPARE(chatsWith(), QStringList({"ana", "luis"}));

        rename("luis", "luis-2");
        QCOMPARE(run_->draftOf("luis-2"), "luis");
        run_->open("luis-2");
        QCOMPARE(run_->entry, "luis");
        QCOMPARE(run_->chat.reply()["id"], "m99");
        run_->chat.close();
        // Of two that are one now, both texts.
        rename("luis-2", "ana");
        QCOMPARE(run_->draftOf("ana"), "luis ana");
        run_->chat.writeDrafts();
        QCOMPARE(chatsWith(), QStringList{"ana"});
        run_->open("ana");
        QCOMPARE(run_->entry, "luis\nana");
        QCOMPARE(run_->chat.reply()["id"], "m99");
        run_->chat.close();

        // It goes with its account.
        run_->peer.say({{"event", "account_removed"}, {"account", "a"}});
        QTRY_VERIFY(run_->accounts.empty());
        run_->chat.writeDrafts();
        QTRY_VERIFY(!QFile::exists(path()));
    }

    // The list has it by its new id already, and the daemon tells of that
    // right after: nothing of it is lost.
    void whatWaitsFollowsAnIdThatTheListKnewFirst()
    {
        const QJsonObject sound = recorded("one.ogg");
        run_->open("ana");
        run_->write("half a sentence");
        run_->chat.replyTo("m99");
        run_->recorder.giveBack("a", "ana", sound);
        run_->open("luis");
        run_->chat.writeDrafts();
        const auto renamed = [this](const char *old, const char *now) {
            run_->peer.say({{"event", "chat_renamed"}, {"account", "a"}, {"old", old}, {"chat", chatOf(now)}});
            QTRY_COMPARE(run_->draftOf(now), "half a sentence");
            QTest::qWait(ChatList::goneMs + 50);
            QCOMPARE(run_->draftOf(now), "half a sentence");
            run_->chat.writeDrafts();
        };
        // After a new connection, and when the program starts.
        run_->chats.replace({chatOf("ana-2"), chatOf("luis")});
        renamed("ana", "ana-2");
        QCOMPARE(chatsWith(), QStringList{"ana-2"});
        again({"ana-3", "luis"});
        renamed("ana-2", "ana-3");
        QCOMPARE(chatsWith(), QStringList{"ana-3"});
        run_->open("ana-3");
        QCOMPARE(run_->entry, "half a sentence");
        QCOMPARE(run_->chat.reply()["id"], "m99");
        QVERIFY(run_->recorder.kept() && QFile::exists(sound["path"].toString()));
    }

    void aRecordingWaitsWithItsChatAndGoesWithIt()
    {
        const QJsonObject one = recorded("one.ogg"), two = recorded("two.ogg"), three = recorded("three.ogg");
        const auto there = [](const QJsonObject &sound) { return QFile::exists(sound["path"].toString()); };
        run_->recorder.giveBack("a", "ana", one);
        run_->recorder.giveBack("a", "luis", two);
        run_->open("luis");
        run_->write("and this");
        run_->chat.close();
        // The list says that it is there, unless there are words to show.
        QCOMPARE(run_->draftOf("ana"), text("Voice message"));
        QCOMPARE(run_->draftOf("luis"), "and this");
        again();
        QVERIFY(there(one) && there(two));
        QCOMPARE(run_->draftOf("ana"), text("Voice message"));
        run_->open("ana");
        QVERIFY(run_->recorder.kept());
        QCOMPARE(run_->recorder.elapsed(), 4200);
        // The messages of its chat may go: it is none of them.
        run_->peer.say({{"event", "chat_removed"}, {"account", "a"}, {"chat", "ana"}});
        run_->peer.say({{"event", "chat"}, {"chat", chatOf("ana")}});
        QTest::qWait(ChatList::goneMs + 50);
        QVERIFY(run_->recorder.kept());

        // One that did not leave waits again, if there is room for it.
        run_->recorder.giveBack("a", "ana", three);
        QVERIFY(there(one) && !there(three));
        // Of two chats that are one now there is one recording.
        rename("luis", "ana");
        QVERIFY(there(one) != there(two));
        QVERIFY(run_->recorder.kept());
        QCOMPARE(run_->entry, "and this");
        // Sent, it does not wait any more.
        run_->recorder.send();
        QTRY_COMPARE(run_->peer.asked("send_media").size(), 1);
        run_->write({});
        run_->chat.writeDrafts();
        QVERIFY(!QFile::exists(path()));

        // One whose chat went while the program was closed goes with it.
        again();
        const QJsonObject four = recorded("four.ogg"), five = recorded("five.ogg");
        run_->recorder.giveBack("a", "marta", four);
        run_->recorder.giveBack("a", "luis", five);
        run_->chat.writeDrafts();
        // Without its file nothing is left of it.
        QFile::remove(five["path"].toString());
        again({"ana"});
        QTRY_VERIFY(!there(four));
        run_->chat.writeDrafts();
        QVERIFY(!QFile::exists(path()));
    }

    void aFileThatCannotBeReadCostsNoMoreThanItHas()
    {
        run_.reset();
        for (const char *broken : {"{ not json", "{\"text\": 1}", "\x01"}) {
            put(broken);
            QVERIFY(DraftFile(path()).read().isEmpty());
        }
        // One entry, or the message in it, does not take the others along.
        put(R"([
            { "chat": "ana", "text": "without an account" },
            { "account": "a", "chat": "luis", "text": "kept", "reply": { "of": "another version" } },
            { "account": "a", "chat": "marta", "text": "", "edit": { "message": 7, "text": "changed" } },
            5
        ])");
        const QList<Kept> all = DraftFile(path()).read();
        QCOMPARE(all.size(), 2);
        QCOMPARE(all[0], Kept({.chat = {"a", "luis"}, .text = "kept"}));
        QCOMPARE(all[1], Kept({.chat = {"a", "marta"}, .text = "changed"}));
        // The next one is written over it.
        DraftFile file(path());
        file.read();
        const QList<Kept> next{{.chat = {"a", "ana"}, .text = "new", .reply = message("m1", 1000)}};
        file.write(next);
        QCOMPARE(DraftFile(path()).read(), next);
    }

    void itIsWrittenOneSecondAfterTheLastChange()
    {
        QCOMPARE(Conversation::quietMs, 1000);
        Conversation::quietMs = 300;
        run_->open("ana");
        for (const char *text : {"h", "he", "hel"}) {
            run_->write(text);
            QTest::qWait(150);
        }
        QVERIFY(!QFile::exists(path()));
        QElapsedTimer time;
        time.start();
        run_->write("hell");
        QTRY_VERIFY(QFile::exists(path()));
        QVERIFY2(time.elapsed() >= 290, qPrintable(QString::number(time.elapsed())));
        QCOMPARE(DraftFile(path()).read().first().text, "hell");
        // The message that it answers counts as well.
        run_->chat.replyTo("m99");
        QTRY_COMPARE(DraftFile(path()).read().first().reply["id"], "m99");
        // Nothing is left of what was sent.
        run_->write({});
        run_->chat.sendText("hell");
        QTRY_VERIFY(!QFile::exists(path()));
        // A file that did not change is not written again.
        run_->write("on");
        QTRY_VERIFY(QFile::exists(path()));
        QFile::remove(path());
        run_->chat.writeDrafts();
        QVERIFY(!QFile::exists(path()));
    }
};

CONFLUENCE_TEST(DraftsTest, "drafts")
#include "drafts.moc"
