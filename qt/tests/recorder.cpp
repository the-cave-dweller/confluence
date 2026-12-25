// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#include "Audio.h"

#include "Accounts.h"
#include "Calls.h"
#include "Conversation.h"
#include "Link.h"
#include "Peer.h"
#include "Programs.h"
#include "Tests.h"
#include "Texts.h"
#include "Transfers.h"

#include <QSignalSpy>

// Voice messages from the microphone to the daemon. What records them here
// writes a few words into the file instead.
class RecorderTest : public QObject
{
    Q_OBJECT
    struct Program {
        Link link;
        Accounts accounts{&link};
        ChatList chats{&link, &accounts};
        Transfers transfers{&link};
        Conversation chat{&link, &accounts, &chats, &transfers};
        Calls calls{&link};
        std::unique_ptr<Recorder> recorder = std::make_unique<Recorder>(&chats, &chat, &calls);
    };
    std::unique_ptr<Peer> peer_;
    std::unique_ptr<Program> p_;
    bool refuses_ = false;
    const int least_ = Recorder::leastMs;

    static QJsonObject chat(const char *id, const char *account = "a") { return {{"account", account}, {"id", id}, {"name", id}, {"kind", "direct"}}; }
    static QString folder(const char *account = "a") { return paths::cacheDir() + QStringLiteral("/media/%1/outgoing").arg(QLatin1String(account)); }
    static QStringList files(const char *account = "a")
    {
        const QDir dir(folder(account));
        QStringList out;
        for (const QString &name : dir.entryList(QDir::Files))
            out.append(dir.filePath(name));
        return out;
    }
    static QByteArray contents(const QString &path)
    {
        QFile file(path);
        return file.open(QIODevice::ReadOnly) ? file.readAll() : QByteArray();
    }
    void say(const char *state)
    {
        peer_->say({{"event", "call"}, {"call", QJsonObject{{"id", "c"}, {"account", "a"}, {"chat", "bea"}, {"state", QJsonObject{{"state", state}}}}}});
    }
    Recorder &recorder() { return *p_->recorder; }
    // Starts and waits for the first samples.
    void record()
    {
        recorder().start();
        QVERIFY(recorder().active());
        QTRY_VERIFY(recorder().level() > 0);
    }

private Q_SLOTS:
    void init()
    {
        // Loud for a tenth of a second and silent from then on.
        standIn("gst-launch-1.0", R"sh(for word; do case $word in location=*) file=${word#location=\"}; file=${file%\"};; esac; done
printf begun >> "$file"
trap 'printf " and ended" >> "$file"; exit 0' INT
head -c 9600 /dev/zero | tr '\0' '\100'
while :; do sleep 0.02; done
)sh");
        standIn("gst-inspect-1.0", "exit 0\n");
        Recorder::leastMs = 0;
        QDir(paths::cacheDir()).removeRecursively();
        refuses_ = false;
        peer_ = std::make_unique<Peer>();
        peer_->answer = [this](const QString &method, const QJsonObject &) -> QJsonObject {
            if (method == "get_messages" || method == "load_older")
                return {{"reply", "messages"}, {"messages", QJsonArray{}}, {"more", false}};
            if (method == "send_media" && refuses_)
                return {{"reply", "error"}, {"message", "not now"}};
            return {{"reply", "ok"}};
        };
        p_ = std::make_unique<Program>();
        QSignalSpy greeted(&p_->link, &Link::greeted);
        p_->link.start();
        QVERIFY(greeted.wait());
        p_->chat.show(chat("ana"));
    }

    void cleanup()
    {
        p_.reset();
        peer_.reset();
        Recorder::limitMs = 30 * 60 * 1000;
        Recorder::leastMs = least_;
    }

    void itIsSentToItsChat()
    {
        record();
        QVERIFY(!recorder().held());
        QTRY_VERIFY(recorder().elapsed() >= 100);
        QCOMPARE(files().size(), 1);
        const QString path = files().first();
        recorder().send();
        // The row is free at once, the file complete a little later.
        QVERIFY(!recorder().active() && !recorder().held());
        QTRY_COMPARE(peer_->asked("send_media").size(), 1);
        QCOMPARE(contents(path), "begun and ended");
        const QJsonObject request = peer_->asked("send_media").first(), media = request["media"].toObject();
        QCOMPARE(request["account"], "a");
        QCOMPARE(request["chat"], "ana");
        QCOMPARE(media["kind"], "voice");
        QCOMPARE(media["path"], path);
        QCOMPARE(media["mime"], "audio/ogg; codecs=opus");
        QVERIFY(media["duration_ms"].toInteger() >= 100);
        QCOMPARE(media["waveform"].toArray().size(), 64);
        QVERIFY(QFile::exists(path));
    }

    void itIsPrivateAndOfItsAccount()
    {
        p_->chat.show(chat("x", "wa-1"));
        record();
        QCOMPARE(files("wa-1").size(), 1);
        QCOMPARE(files("a").size(), 0);
        constexpr QFile::Permissions others = QFile::ReadGroup | QFile::WriteGroup | QFile::ExeGroup | QFile::ReadOther | QFile::WriteOther | QFile::ExeOther;
        const QString path = files("wa-1").first();
        QVERIFY(!(QFile::permissions(path) & (others | QFile::ExeOwner)));
        // So is every folder made for it.
        for (QString made = folder("wa-1"); made.size() >= paths::cacheDir().size(); made = QFileInfo(made).path())
            QVERIFY2(!(QFile::permissions(made) & others), qPrintable(made));
        recorder().discard();
        QVERIFY(!recorder().active() && !recorder().held());
        QVERIFY(!QFile::exists(path));

        // One that was there already is closed, too.
        QVERIFY(QFile::setPermissions(folder("wa-1"), QFile::Permissions(0x7755)));
        record();
        QVERIFY(!(QFile::permissions(folder("wa-1")) & others));
        recorder().discard();
        QCOMPARE(peer_->asked("send_media").size(), 0);
    }

    void aNameThatIsNoFolderIsNotUsedAsOne()
    {
        QSignalSpy failed(&recorder(), &Recorder::toast);
        for (const char *account : {"..", ".", "../b", "a/b", ""}) {
            p_->chat.show(chat("x", account));
            recorder().start();
            QVERIFY2(!recorder().active(), account);
        }
        QCOMPARE(failed.size(), 5);
        QVERIFY(!QFileInfo::exists(paths::cacheDir() + QStringLiteral("/media")));
    }

    void recordingShorterThan700MsIsDiscarded()
    {
        QCOMPARE(least_, 700);
        Recorder::leastMs = least_;
        QSignalSpy said(&recorder(), &Recorder::toast);
        // Sent, or ended by something else.
        record();
        recorder().send();
        QVERIFY(!recorder().active() && !recorder().held());
        record();
        p_->chat.show(chat("bea"));
        p_->chat.show(chat("ana"));
        QVERIFY(!recorder().held());
        QCOMPARE(said.size(), 2);
        QCOMPARE(said.first().first().toString(), text("Recording too short"));
        QCOMPARE(files().size(), 0);
        // The user knows of one that is thrown away.
        record();
        recorder().discard();
        QCOMPARE(said.size(), 2);

        record();
        QTRY_VERIFY(recorder().elapsed() >= 750);
        recorder().send();
        QTRY_COMPARE(peer_->asked("send_media").size(), 1);
        const QJsonObject request = peer_->asked("send_media").first();
        QVERIFY(request["media"]["duration_ms"].toInteger() >= 700);
        QCOMPARE(said.size(), 2);
    }

    void withoutWhatMakesTheFileItSaysWhatIsMissing()
    {
        standIn("gst-inspect-1.0", "[ \"$2\" != opusenc ]\n");
        QSignalSpy said(&recorder(), &Recorder::toast);
        recorder().start();
        QVERIFY(!recorder().active());
        QCOMPARE(said.size(), 1);
        QCOMPARE(said.first().first().toString(), text("Voice messages need the GStreamer Opus plugin (gstreamer1.0-plugins-base)."));
        QCOMPARE(files().size(), 0);
        // It was installed meanwhile.
        standIn("gst-inspect-1.0", "exit 0\n");
        record();
        recorder().discard();
        // Where nobody can tell, it is tried.
        p_->recorder = std::make_unique<Recorder>(&p_->chats, &p_->chat, &p_->calls);
        standIn("gst-inspect-1.0", "kill -9 $$\n");
        p_->chat.show(chat("bea"));
        record();
        recorder().discard();
    }

    // Opening another conversation, or none, ends it; it waits in its own.
    void itWaitsInTheConversationThatWasLeft()
    {
        record();
        const QString path = files().first();
        p_->chat.show(chat("bea"));
        QVERIFY(!recorder().active() && !recorder().held());
        // The microphone is closed.
        QTRY_COMPARE(contents(path), "begun and ended");
        // This one has a recording of its own meanwhile.
        record();
        QCOMPARE(files().size(), 2);
        recorder().discard();
        QCOMPARE(files(), QStringList{path});

        p_->chat.close();
        QVERIFY(!recorder().held());
        p_->chat.show(chat("ana"));
        QVERIFY(recorder().held());
        const qint64 length = recorder().elapsed();
        QVERIFY(length > 0);
        QTest::qWait(30);
        QCOMPARE(recorder().elapsed(), length);
        QCOMPARE(recorder().level(), 0);
        // No other is recorded over it.
        recorder().start();
        QVERIFY(recorder().held());
        QCOMPARE(files(), QStringList{path});

        recorder().send();
        QVERIFY(!recorder().held());
        QTRY_COMPARE(peer_->asked("send_media").size(), 1);
        const QJsonObject request = peer_->asked("send_media").first();
        QCOMPARE(request["chat"], "ana");
        QCOMPARE(request["media"]["path"], path);
        QCOMPARE(request["media"]["duration_ms"].toInteger(), length);
    }

    // Loading the conversation again, as after a reconnection, is no leave.
    void itGoesOnWhenTheConversationIsLoadedAgain()
    {
        record();
        p_->chat.reload();
        QTRY_VERIFY(!p_->chat.loading());
        QVERIFY(recorder().active());
        recorder().discard();
    }

    void aCallEndsIt_data()
    {
        QTest::addColumn<QByteArray>("state");
        QTest::newRow("that rings") << QByteArray("ringing");
        QTest::newRow("that is made") << QByteArray("dialing");
    }
    void aCallEndsIt()
    {
        QFETCH(const QByteArray, state);
        record();
        say(state);
        QTRY_VERIFY(recorder().held());
        QVERIFY(!recorder().active());
        // Sent before the file is complete, it goes when it is.
        recorder().send();
        QTRY_COMPARE(peer_->asked("send_media").size(), 1);
        QCOMPARE(contents(files().first()), "begun and ended");
    }

    void itEndsAtItsLongestLength()
    {
        QCOMPARE(Recorder::limitMs, 1'800'000);
        Recorder::limitMs = 300;
        QSignalSpy failed(&recorder(), &Recorder::toast);
        record();
        QTRY_VERIFY(recorder().held());
        QVERIFY(recorder().elapsed() >= 300);
        QVERIFY(recorder().elapsed() < 2000);
        QTRY_COMPARE(contents(files().first()), "begun and ended");
        QCOMPARE(peer_->asked("send_media").size(), 0);
        QCOMPARE(failed.size(), 0);
        recorder().discard();
        QCOMPARE(files().size(), 0);
    }

    void oneThatIsNotTakenComesBack()
    {
        refuses_ = true;
        record();
        recorder().send();
        QTRY_VERIFY(recorder().held());
        QCOMPARE(files().size(), 1);
        const qint64 length = recorder().elapsed();
        QVERIFY(length > 0);
        // Also after its chat was left.
        recorder().send();
        p_->chat.show(chat("bea"));
        QTRY_COMPARE(peer_->asked("send_media").size(), 2);
        QTest::qWait(30);
        QVERIFY(!recorder().held());
        p_->chat.show(chat("ana"));
        QVERIFY(recorder().held());
        QCOMPARE(recorder().elapsed(), length);

        // With another by now, there is nowhere to offer it.
        const QString path = files().first();
        recorder().send();
        record();
        QTRY_COMPARE(peer_->asked("send_media").size(), 3);
        QTRY_VERIFY(!QFile::exists(path));
        QVERIFY(recorder().active());
        QCOMPARE(files().size(), 1);
    }

    // One that is emptied goes and is back at once.
    void itStaysInAChatThatIsEmptied()
    {
        p_->chats.replace({chat("ana"), chat("bea")});
        const auto empty = [this](const char *id) {
            peer_->say({{"event", "chat_removed"}, {"account", "a"}, {"chat", id}});
            peer_->say({{"event", "chat"}, {"chat", chat(id)}});
            QTest::qWait(ChatList::goneMs + 100);
        };
        record();
        empty("ana");
        QVERIFY(recorder().active());
        p_->chat.show(chat("bea"));
        empty("ana");
        QCOMPARE(files().size(), 1);
        p_->chat.show(chat("ana"));
        QVERIFY(recorder().held());
    }

    void itGoesOnInARenamedChat()
    {
        p_->chats.replace({chat("ana"), chat("bea")});
        record();
        QSignalSpy lost(&recorder(), &Recorder::toast);
        peer_->say({{"event", "chat_renamed"}, {"account", "a"}, {"old", "ana"}, {"chat", chat("otto")}});
        QTRY_COMPARE(p_->chat.chat(), "otto");
        QVERIFY(recorder().active());
        // The other one is told of as gone.
        peer_->say({{"event", "chat_removed"}, {"account", "a"}, {"chat", "ana"}});
        QTest::qWait(ChatList::goneMs + 100);
        QVERIFY(recorder().active());
        // It waits there when that is left, and is there under the next id.
        p_->chat.show(chat("bea"));
        peer_->say({{"event", "chat_renamed"}, {"account", "a"}, {"old", "otto"}, {"chat", chat("olaf")}});
        QTRY_VERIFY(p_->chats.contains({"a", "olaf"}));
        p_->chat.show(chat("olaf"));
        QVERIFY(recorder().held());
        recorder().send();
        QTRY_COMPARE(peer_->asked("send_media").size(), 1);
        QCOMPARE(peer_->asked("send_media").first()["chat"], "olaf");
        QCOMPARE(lost.size(), 0);
    }

    // Two chats turn out to be one, which has room for one recording.
    void ofTwoTheOneInSightStays()
    {
        p_->chats.replace({chat("ana"), chat("bea")});
        record();
        p_->chat.show(chat("bea"));
        record();
        QCOMPARE(files().size(), 2);
        peer_->say({{"event", "chat_renamed"}, {"account", "a"}, {"old", "ana"}, {"chat", chat("bea")}});
        QTRY_COMPARE(files().size(), 1);
        QVERIFY(recorder().active());
        recorder().discard();
        QCOMPARE(files().size(), 0);
    }

    void itGoesWithItsChatAndWithTheProgram()
    {
        p_->chats.replace({chat("ana"), chat("bea")});
        record();
        p_->chat.show(chat("bea"));
        record();
        recorder().keep();
        QVERIFY(recorder().held());
        QCOMPARE(files().size(), 2);
        peer_->say({{"event", "chat_removed"}, {"account", "a"}, {"chat", "ana"}});
        QTRY_COMPARE(files().size(), 1);
        QVERIFY(recorder().held());
        p_->recorder.reset();
        QCOMPARE(files().size(), 0);
    }

    void aMicrophoneThatCannotBeUsed_data()
    {
        QTest::addColumn<QByteArray>("script");
        QTest::newRow("it says so") << QByteArray("exit 1\n");
        QTest::newRow("it is not there") << QByteArray();
    }
    void aMicrophoneThatCannotBeUsed()
    {
        QFETCH(const QByteArray, script);
        const QByteArray path = qgetenv("PATH");
        standIn("gst-launch-1.0", script);
        if (script.isEmpty())
            qputenv("PATH", "/nonexistent");
        QSignalSpy failed(&recorder(), &Recorder::toast);
        recorder().start();
        QTRY_COMPARE(failed.size(), 1);
        qputenv("PATH", path);
        QVERIFY(!recorder().active() && !recorder().held());
        QCOMPARE(files().size(), 0);
    }
};

CONFLUENCE_TEST(RecorderTest, "recorder")
#include "recorder.moc"
