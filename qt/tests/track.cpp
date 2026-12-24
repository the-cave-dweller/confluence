// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#include "Track.h"

#include "Tests.h"
#include "Texts.h"

#include <QJsonArray>
#include <QTemporaryDir>

// What can be listened to, and what follows it.
class TrackTest : public QObject
{
    Q_OBJECT
    static QJsonObject message(const char *id, qint64 time, const char *kind = "voice")
    {
        const QJsonObject content = *kind ? QJsonObject{{"type", "media"}, {"kind", kind}, {"duration_ms", 7000}, {"state", "remote"}} : QJsonObject{{"type", "text"}, {"body", "words"}};
        return {{"account", "a"}, {"chat", "c"}, {"id", id}, {"ts", time}, {"sender_name", "Ana"}, {"content", content}};
    }
    static QJsonObject with(QJsonObject message, const char *key, const QJsonValue &value)
    {
        QJsonObject content = message["content"].toObject();
        content[key] = value;
        message["content"] = content;
        return message;
    }
    static QStringList waiting(const Queue &queue)
    {
        QStringList out;
        for (const Track &track : queue.tracks())
            out.append(track.message);
        return out;
    }

private Q_SLOTS:
    void aMessageAsATrack()
    {
        const auto note = Track::of(with(message("m", 5), "path", "/x/voice.ogg"));
        QVERIFY(note && note->voice && note->unheard && !note->outgoing && !note->gone);
        QCOMPARE(note->chat, ChatKey("a", "c"));
        QCOMPARE(note->who, "Ana");
        QCOMPARE(note->length, 7000);
        QCOMPARE(note->label(), text("Voice message"));
        QCOMPARE(note->name(), "a\nc\nm");
        QJsonObject own = message("m", 5);
        own["outgoing"] = true;
        QCOMPARE(Track::of(own)->who, text("You"));
        // The user has nothing to listen to in what they said.
        QVERIFY(!Track::of(own)->unheard);
        QJsonObject heard = message("m", 5);
        heard["played"] = true;
        QVERIFY(!Track::of(heard)->unheard);
        QCOMPARE(Track::of(message("s", 5, "audio"))->label(), text("Audio"));
        QCOMPARE(Track::of(with(message("s", 5, "audio"), "file_name", "Song.ogg"))->label(), "Song.ogg");
        QVERIFY(!Track::of(message("i", 5, "image")));
        QVERIFY(!Track::of(message("t", 5, "")));
    }

    void queueIsTheLaterVoiceNotesOnly()
    {
        const QList<QJsonObject> all{message("a", 1), message("b", 2, ""), message("c", 3, "audio"), message("d", 4), message("e", 5, "image"), message("f", 6)};
        QCOMPARE(waiting(Queue(all)), QStringList({"d", "f"}));
        // An audio file goes on with nothing.
        QCOMPARE(waiting(Queue(all.mid(2))), QStringList());
        QCOMPARE(waiting(Queue(QList<QJsonObject>())), QStringList());
        QList<QJsonObject> many;
        for (int i = 0; i < 80; ++i)
            many.append(message(qPrintable(QString::number(i)), i));
        QCOMPARE(Queue(many).tracks().size(), 50);
        QCOMPARE(Queue(many).tracks().first().message, "1");
    }

    void queueTakesInWhatArrivesAfterTheOneThatPlays()
    {
        const Track current = *Track::of(message("b", 20));
        Queue queue({message("b", 20), message("d", 40)});
        // One from before it, itself, and other kinds.
        for (const QJsonObject &other : {message("a", 10), message("b", 20), message("x", 50, ""), message("y", 50, "audio")})
            queue.take(other, current);
        QCOMPARE(waiting(queue), QStringList({"d"}));
        queue.take(message("e", 50), current);
        queue.take(message("c", 30), current);
        QCOMPARE(waiting(queue), QStringList({"c", "d", "e"}));
        // One it has keeps its place and gets what is new of it.
        queue.take(with(message("d", 40), "path", "/x/d.ogg"), current);
        QCOMPARE(waiting(queue), QStringList({"c", "d", "e"}));
        QCOMPARE(queue.tracks()[1].path, "/x/d.ogg");
        // One that was deleted is a voice message no more.
        QJsonObject deleted = message("c", 30, "");
        queue.take(deleted, current);
        QCOMPARE(waiting(queue), QStringList({"d", "e"}));
    }

    void queueSkipsANoteThatIsGone()
    {
        QTemporaryDir folder;
        QFile file(folder.filePath("here.ogg"));
        QVERIFY(file.open(QIODevice::WriteOnly));
        const QJsonObject gone = with(message("b", 2), "state", "gone");
        Queue queue({message("a", 1), gone, message("c", 3)});
        QVERIFY(!queue.empty());
        QCOMPARE(queue.next()->message, "c");
        QVERIFY(!queue.next());
        Queue none({message("a", 1), gone});
        QVERIFY(none.empty());
        // Gone there, but its file is still here.
        Queue here({message("a", 1), with(gone, "path", file.fileName())});
        QVERIFY(!here.empty());
        QCOMPARE(here.next()->message, "b");
        Queue put;
        put.putFirst(*Track::of(message("z", 9)));
        put.forget("other");
        QVERIFY(!put.empty());
        put.forget("z");
        QVERIFY(put.empty());
    }

    // The file it was opened from stays the one it is, but whether it was
    // listened to does not go back.
    void whatIsReportedOfTheOneThatPlays()
    {
        Track track = *Track::of(message("m", 5));
        track.refresh(with(message("other", 5), "path", "/x/other.ogg"));
        QCOMPARE(track.path, "");
        track.refresh(with(message("m", 5), "path", "/x/m.ogg"));
        QCOMPARE(track.path, "/x/m.ogg");
        QVERIFY(track.unheard);
        track.unheard = false;
        track.refresh(message("m", 5));
        QVERIFY(!track.unheard);
        track.refresh(message("m", 5, ""));
        QVERIFY(track.voice);
    }

    void speedCycles100150200()
    {
        QCOMPARE(speed::next(100), 150);
        QCOMPARE(speed::next(150), 200);
        QCOMPARE(speed::next(200), 100);
        QCOMPARE(speed::next(175), 100);
        for (const auto &[asked, given] : {std::pair(0, 100), std::pair(120, 100), std::pair(130, 150), std::pair(900, 200)})
            QCOMPARE(speed::nearest(asked), given);
    }

    void speedLabelUsesTheDecimalMark()
    {
        QCOMPARE(speed::label(100, ','), "1×");
        QCOMPARE(speed::label(150, ','), "1,5×");
        QCOMPARE(speed::label(150, '.'), "1.5×");
        QCOMPARE(speed::label(200, ','), "2×");
    }
};

CONFLUENCE_TEST(TrackTest, "track")
#include "track.moc"
