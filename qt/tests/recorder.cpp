// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#include "Audio.h"

#include "Accounts.h"
#include "Calls.h"
#include "Conversation.h"
#include "Link.h"
#include "Microphone.h"
#include "Peer.h"
#include "Programs.h"
#include "Tests.h"
#include "Texts.h"
#include "Transfers.h"

#include <QSignalSpy>
#include <QtEndian>

// Voice messages from the microphone to the daemon. The microphone is a tone.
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
    const int least_ = Recorder::leastMs, patience_ = Microphone::patienceMs;
    const QByteArray tone_ = qgetenv("CONFLUENCE_MICROPHONE");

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
    // What there is in a file of Ogg: how much of a sound at 48 kHz, in how many
    // pages, and whether the last one says that it is.
    struct Pages {
        int count = 0;
        qint64 length = 0;
        bool over = false;
    };
    static Pages pagesOf(const QString &path)
    {
        QFile file(path);
        if (!file.open(QIODevice::ReadOnly))
            return {};
        const QByteArray all = file.readAll();
        Pages out;
        for (qsizetype at = 0; at + 27 <= all.size() && all.mid(at, 4) == "OggS";) {
            const auto *page = reinterpret_cast<const uchar *>(all.constData() + at);
            qsizetype size = 27 + page[26];
            for (int i = 0; i < page[26] && at + 27 + i < all.size(); ++i)
                size += page[27 + i];
            // One that was not written as a whole.
            if (at + size > all.size())
                break;
            ++out.count;
            out.over = page[5] & 4;
            if (const auto samples = qFromLittleEndian<qint64>(page + 6); samples > 0)
                out.length = samples / 48;
            at += size;
        }
        return out;
    }
    static bool isOver(const QString &path) { return pagesOf(path).over; }
    void say(const char *state)
    {
        peer_->say({{"event", "call"}, {"call", QJsonObject{{"id", "c"}, {"account", "a"}, {"chat", "bea"}, {"state", QJsonObject{{"state", state}}}}}});
    }
    Recorder &recorder() { return *p_->recorder; }
    // Has another microphone be opened, which may be silent for so long.
    void listenTo(const QByteArray &microphone, int patience)
    {
        qputenv("CONFLUENCE_MICROPHONE", microphone);
        Microphone::patienceMs = patience;
    }
    // One that gives a tone for about 300 ms, and nothing after that. It reports
    // no error, nor that it is over.
    QByteArray fallsSilent() const { return tone_ + " num-buffers=15 ! c. audiotestsrc is-live=true ! identity drop-probability=1 ! c. concat name=c"; }
    // Starts and waits for the first samples.
    void record()
    {
        recorder().start();
        QVERIFY(recorder().active());
        QTRY_VERIFY(!recorder().levels().isEmpty());
        QVERIFY(recorder().levels().last().toInt() > 0);
    }

private Q_SLOTS:
    void initTestCase()
    {
        if (!withATone())
            QSKIP("GStreamer has not what a recording takes");
    }

    void init()
    {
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
        listenTo(tone_, patience_);
    }

    void itIsSentToItsChat()
    {
        record();
        QVERIFY(!recorder().kept());
        QTRY_VERIFY(recorder().elapsed() >= 100);
        QCOMPARE(files().size(), 1);
        const QString path = files().first();
        recorder().send();
        // The row is free at once, the file complete a little later.
        QVERIFY(!recorder().active() && !recorder().kept());
        QTRY_COMPARE(peer_->asked("send_media").size(), 1);
        const Pages pages = pagesOf(path);
        QVERIFY(pages.over);
        const QJsonObject request = peer_->asked("send_media").first(), media = request["media"].toObject();
        QCOMPARE(request["account"], "a");
        QCOMPARE(request["chat"], "ana");
        QCOMPARE(media["kind"], "voice");
        QCOMPARE(media["path"], path);
        QCOMPARE(media["mime"], "audio/ogg; codecs=opus");
        QVERIFY(media["duration_ms"].toInteger() >= 100);
        QVERIFY2(qAbs(pages.length - media["duration_ms"].toInteger()) <= 100, qPrintable(QString::number(pages.length)));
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
        QVERIFY(!recorder().active() && !recorder().kept());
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
        QVERIFY(!recorder().active() && !recorder().kept());
        record();
        p_->chat.show(chat("bea"));
        p_->chat.show(chat("ana"));
        QVERIFY(!recorder().kept());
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
        GstPluginFeature *encoder = gst_registry_lookup_feature(gst_registry_get(), "opusenc");
        QVERIFY(encoder);
        gst_registry_remove_feature(gst_registry_get(), encoder);
        QSignalSpy said(&recorder(), &Recorder::toast);
        recorder().start();
        QTRY_COMPARE(said.size(), 1);
        QVERIFY(!recorder().active() && !recorder().kept());
        QCOMPARE(said.first().first().toString(), text("Voice messages need the GStreamer Opus plugin (gstreamer1.0-plugins-base)."));
        QCOMPARE(files().size(), 0);
        // It was installed meanwhile.
        gst_registry_add_feature(gst_registry_get(), encoder);
        gst_object_unref(encoder);
        record();
        recorder().discard();
    }

    // The time that it rested is in no part of it, and it is one file.
    void aPauseIsNoPartOfARecording()
    {
        QElapsedTimer since;
        record();
        QTRY_VERIFY(recorder().elapsed() >= 300);
        QCOMPARE(recorder().look(), "runs");
        recorder().pause();
        QCOMPARE(recorder().look(), "paused");
        // The microphone is closed, and nobody is told that somebody records.
        QVERIFY(!recorder().active() && !recorder().kept());
        QTest::qWait(200);
        since.start();
        const qint64 before = recorder().elapsed();
        QVERIFY(recorder().levels().isEmpty());
        QCOMPARE(recorder().waveform().size(), 64);
        QTest::qWait(500);
        QCOMPARE(recorder().elapsed(), before);
        recorder().resume();
        QVERIFY(recorder().active());
        QTRY_VERIFY(recorder().elapsed() >= before + 300);
        recorder().pause();
        recorder().resume();
        recorder().send();
        QTRY_COMPARE(peer_->asked("send_media").size(), 1);
        const QString path = files().first();
        QCOMPARE(files().size(), 1);
        const qint64 length = peer_->asked("send_media").first()["media"].toObject()["duration_ms"].toInteger();
        QVERIFY(length >= before + 300 && length <= before + since.elapsed() - 400);
        const Pages pages = pagesOf(path);
        QVERIFY(pages.over);
        QVERIFY2(qAbs(pages.length - length) <= 100, qPrintable(QStringLiteral("%1 of %2").arg(pages.length).arg(length)));
    }

    // While it rests it can be heard as far as it got.
    void aRecordingIsWrittenAsItComes()
    {
        record();
        QVERIFY(!recorder().soFar());
        QTRY_VERIFY(recorder().elapsed() >= 600);
        const QString path = files().first();
        QVERIFY(pagesOf(path).count > 3);
        recorder().pause();
        QTRY_VERIFY(pagesOf(path).length >= 400);
        QVERIFY(!isOver(path));
        QVERIFY(recorder().soFar()->isTake());
        QCOMPARE(recorder().soFar()->path, path);
        // To go on takes it from whoever plays it.
        QSignalSpy hushed(&recorder(), &Recorder::hushed);
        recorder().resume();
        QCOMPARE(hushed.size(), 1);
        QVERIFY(!recorder().soFar());
        recorder().discard();
        QTRY_COMPARE(files().size(), 0);
    }

    // One that is paused is kept as one that is not: when the chat is left, when
    // a call comes, and sent from there.
    void whatIsPausedIsKeptToo()
    {
        record();
        recorder().pause();
        const QString path = files().first();
        p_->chat.show(chat("bea"));
        QCOMPARE(recorder().look(), "");
        QTRY_VERIFY(isOver(path));
        p_->chat.show(chat("ana"));
        QCOMPARE(recorder().look(), "kept");
        QTRY_VERIFY(recorder().elapsed() > 0);
        QCOMPARE(recorder().waveform().size(), 64);
        recorder().discard();

        record();
        recorder().pause();
        say("ringing");
        QTRY_COMPARE(recorder().look(), "kept");
        recorder().resume();
        QCOMPARE(recorder().look(), "kept");
        recorder().send();
        QTRY_COMPARE(peer_->asked("send_media").size(), 1);
        QVERIFY(isOver(files().first()));
    }

    void aFingerHoldsIt()
    {
        QSignalSpy said(&recorder(), &Recorder::toast), slid(&recorder(), &Recorder::slid);
        recorder().press();
        QCOMPARE(recorder().look(), "held");
        QVERIFY(!recorder().lasts());
        QTRY_VERIFY(recorder().lasts());
        QTRY_VERIFY(!recorder().levels().isEmpty());
        recorder().moves(-50, 0);
        QCOMPARE(recorder().hint(), 0.5);
        recorder().release();
        QCOMPARE(recorder().look(), "");
        QTRY_COMPARE(peer_->asked("send_media").size(), 1);

        // Thrown away, and the user is told.
        recorder().press();
        QCOMPARE(recorder().hint(), 1.0);
        QTRY_VERIFY(!recorder().levels().isEmpty());
        recorder().moves(-120, 0);
        QCOMPARE(recorder().look(), "");
        QCOMPARE(said.size(), 1);
        QCOMPARE(said.first().first().toString(), text("Recording cancelled"));
        recorder().release();
        QTRY_COMPARE(files().size(), 1);

        // It goes on without the finger, after a tap too.
        recorder().press();
        recorder().moves(0, -64);
        QCOMPARE(recorder().look(), "runs");
        recorder().release();
        QCOMPARE(recorder().look(), "runs");
        recorder().discard();
        recorder().press();
        recorder().release();
        QCOMPARE(recorder().look(), "runs");
        QVERIFY(!recorder().lasts());
        recorder().discard();
        QCOMPARE(peer_->asked("send_media").size(), 1);
        QCOMPARE(said.size(), 1);

        // A call while it is held keeps it, and the finger has nothing any more.
        recorder().press();
        QTRY_VERIFY(!recorder().levels().isEmpty());
        say("ringing");
        QTRY_COMPARE(recorder().look(), "kept");
        recorder().release();
        QCOMPARE(recorder().look(), "kept");
    }

    // Opening another conversation, or none, ends it; it waits in its own.
    void itWaitsInTheConversationThatWasLeft()
    {
        record();
        const QString path = files().first();
        p_->chat.show(chat("bea"));
        QVERIFY(!recorder().active() && !recorder().kept());
        // The microphone is closed.
        QTRY_VERIFY(isOver(path));
        // This one has a recording of its own meanwhile.
        record();
        QCOMPARE(files().size(), 2);
        recorder().discard();
        QCOMPARE(files(), QStringList{path});

        p_->chat.close();
        QVERIFY(!recorder().kept());
        p_->chat.show(chat("ana"));
        QVERIFY(recorder().kept());
        const qint64 length = recorder().elapsed();
        QVERIFY(length > 0);
        QTest::qWait(30);
        QCOMPARE(recorder().elapsed(), length);
        QVERIFY(recorder().levels().isEmpty());
        // No other is recorded over it.
        recorder().start();
        QVERIFY(recorder().kept());
        QCOMPARE(files(), QStringList{path});

        recorder().send();
        QVERIFY(!recorder().kept());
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
        QTRY_VERIFY(recorder().kept());
        QVERIFY(!recorder().active());
        // Sent before the file is complete, it goes when it is.
        recorder().send();
        QTRY_COMPARE(peer_->asked("send_media").size(), 1);
        QVERIFY(isOver(files().first()));
    }

    void itEndsAtItsLongestLength()
    {
        QCOMPARE(Recorder::limitMs, 1'800'000);
        Recorder::limitMs = 1000;
        QSignalSpy failed(&recorder(), &Recorder::toast);
        record();
        // The time it is paused does not count.
        recorder().pause();
        QTest::qWait(1200);
        recorder().resume();
        QTest::qWait(200);
        QVERIFY(recorder().active());
        QTRY_VERIFY(recorder().kept());
        QVERIFY(recorder().elapsed() >= 300);
        QVERIFY(recorder().elapsed() < 2000);
        QTRY_VERIFY(isOver(files().first()));
        QCOMPARE(peer_->asked("send_media").size(), 0);
        QCOMPARE(failed.size(), 0);
        recorder().discard();
        QCOMPARE(files().size(), 0);
    }

    // The limit is one of time, not of what the microphone hears.
    void itEndsAtItsLongestLengthInSilenceToo()
    {
        listenTo(fallsSilent(), patience_);
        Recorder::limitMs = 1500;
        QSignalSpy failed(&recorder(), &Recorder::toast);
        record();
        QTRY_VERIFY(recorder().kept());
        QVERIFY2(recorder().elapsed() > 100 && recorder().elapsed() < 1000, qPrintable(QString::number(recorder().elapsed())));
        QCOMPARE(failed.size(), 0);
        QTRY_VERIFY(isOver(files().first()));
    }

    void oneThatIsNotTakenComesBack()
    {
        refuses_ = true;
        record();
        recorder().send();
        QTRY_VERIFY(recorder().kept());
        QCOMPARE(files().size(), 1);
        const qint64 length = recorder().elapsed();
        QVERIFY(length > 0);
        // Also after its chat was left.
        recorder().send();
        p_->chat.show(chat("bea"));
        QTRY_COMPARE(peer_->asked("send_media").size(), 2);
        QTest::qWait(30);
        QVERIFY(!recorder().kept());
        p_->chat.show(chat("ana"));
        QVERIFY(recorder().kept());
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
        QVERIFY(recorder().kept());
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
        QVERIFY(recorder().kept());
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
        QVERIFY(recorder().kept());
        QCOMPARE(files().size(), 2);
        peer_->say({{"event", "chat_removed"}, {"account", "a"}, {"chat", "ana"}});
        QTRY_COMPARE(files().size(), 1);
        QVERIFY(recorder().kept());
        p_->recorder.reset();
        QCOMPARE(files().size(), 0);
    }

    void aMicrophoneThatCannotBeUsed_data()
    {
        QTest::addColumn<QByteArray>("microphone");
        QTest::newRow("it is not there") << QByteArray("nosuchmicrophone");
        QTest::newRow("it does not open") << QByteArray("filesrc location=/nonexistent");
        QTest::newRow("it says nothing") << QByteArray("audiotestsrc is-live=true ! identity drop-probability=1");
    }
    void aMicrophoneThatCannotBeUsed()
    {
        QFETCH(const QByteArray, microphone);
        listenTo(microphone, 500);
        QSignalSpy failed(&recorder(), &Recorder::toast);
        recorder().press();
        QTRY_COMPARE(failed.size(), 1);
        QCOMPARE(failed.first().first().toString(), text("Could not record audio"));
        QVERIFY(!recorder().active() && !recorder().kept());
        QCOMPARE(files().size(), 0);
        recorder().release();
        QCOMPARE(recorder().look(), "");
        QCOMPARE(failed.size(), 1);
    }

    // A slow one has its whole time after a pause that came before its sound.
    void aPauseTakesNoPatience()
    {
        listenTo("audiotestsrc is-live=true num-buffers=25 ! identity drop-probability=1 ! c. " + tone_ + " ! c. concat name=c", 1000);
        QSignalSpy failed(&recorder(), &Recorder::toast);
        recorder().start();
        QTest::qWait(100);
        recorder().pause();
        QCOMPARE(recorder().elapsed(), 0);
        QTest::qWait(1300);
        recorder().resume();
        QTRY_VERIFY(recorder().elapsed() >= 300);
        QVERIFY(recorder().active());
        QCOMPARE(failed.size(), 0);
        recorder().discard();
    }

    void whatWasHeardUntilTheMicrophoneFailedIsKept_data()
    {
        QTest::addColumn<QByteArray>("microphone");
        QTest::newRow("it says so") << tone_ + " ! identity error-after=30";
        QTest::newRow("it falls silent") << fallsSilent();
    }
    void whatWasHeardUntilTheMicrophoneFailedIsKept()
    {
        QFETCH(const QByteArray, microphone);
        listenTo(microphone, 1000);
        QSignalSpy failed(&recorder(), &Recorder::toast);
        record();
        QTRY_COMPARE(failed.size(), 1);
        QCOMPARE(failed.first().first().toString(), text("Could not record audio"));
        QCOMPARE(recorder().look(), "kept");
        QVERIFY(recorder().elapsed() > 100);
        recorder().send();
        QTRY_COMPARE(peer_->asked("send_media").size(), 1);
    }
};

CONFLUENCE_TEST(RecorderTest, "recorder")
#include "recorder.moc"
