// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#include "Mpris.h"

#include "Accounts.h"
#include "Audio.h"
#include "Background.h"
#include "Calls.h"
#include "Conversation.h"
#include "Link.h"
#include "Settings.h"
#include "Tests.h"
#include "Texts.h"
#include "Transfers.h"

#include <QRegularExpression>
#include <QSignalSpy>

// What the system is told of the player. There is no bus here.
class MprisTest : public QObject
{
    Q_OBJECT
    static Track track()
    {
        Track out;
        out.chat = {"wa-1", "52155@s.whatsapp.net"};
        out.message = "3EB0C7";
        out.who = "Ana";
        out.length = 7000;
        return out;
    }
    static PlayState state()
    {
        PlayState out;
        out.track = track();
        out.playing = true;
        out.length = 7000;
        out.position = 3000;
        return out;
    }

private Q_SLOTS:
    void thePropertiesFollowThePlayer()
    {
        PlayState now = state();
        const QVariantMap first = Mpris::properties(now);
        QCOMPARE(first["PlaybackStatus"], "Playing");
        QCOMPARE(first["Rate"], 1.0);
        QCOMPARE(first["CanGoNext"], false);
        for (const char *can : {"CanGoPrevious", "CanPlay", "CanPause", "CanSeek", "CanControl"})
            QCOMPARE(first[can], true);
        const QVariantMap about = first["Metadata"].toMap();
        QCOMPARE(about["mpris:length"].toLongLong(), 7'000'000);
        QCOMPARE(about["xesam:title"], textWith("Voice message from {}", "Ana"));
        QCOMPARE(about["mpris:trackid"].value<QDBusObjectPath>().path(), Mpris::pathOf(now.track));

        // Only what changed is told; that time goes by is not.
        now.position = 4000;
        QCOMPARE(Mpris::changes(first, Mpris::properties(now)), QVariantMap());
        now.playing = false;
        now.speed = 150;
        now.more = true;
        QCOMPARE(Mpris::changes(first, Mpris::properties(now)), (QVariantMap{{"PlaybackStatus", "Paused"}, {"Rate", 1.5}, {"CanGoNext", true}}));
        // One that is on its way counts as playing and has no place to go to.
        now.playing = now.waiting = true;
        now.length = 0;
        const QVariantMap waiting = Mpris::properties(now);
        QCOMPARE(waiting["PlaybackStatus"], "Playing");
        QCOMPARE(waiting["CanSeek"], false);
        QVERIFY(!waiting["Metadata"].toMap().contains("mpris:length"));
        // The next one has another name, whatever else is the same.
        PlayState next = state();
        next.track->message = "3EB0C8";
        QCOMPARE(Mpris::changes(first, Mpris::properties(next)).keys(), QStringList({"Metadata"}));
    }

    void nothingLoadedIsAPlayerThatStopped()
    {
        const QVariantMap none = Mpris::properties({});
        QCOMPARE(none["PlaybackStatus"], "Stopped");
        for (const char *can : {"CanGoNext", "CanGoPrevious", "CanPlay", "CanPause", "CanSeek"})
            QCOMPARE(none[can], false);
        const QVariantMap about = none["Metadata"].toMap();
        QCOMPARE(about.keys(), QStringList({"mpris:trackid"}));
        QCOMPARE(about["mpris:trackid"].value<QDBusObjectPath>().path(), "/org/mpris/MediaPlayer2/TrackList/NoTrack");
    }

    void theTitleIsWhoseVoiceItIsOrTheNameOfTheFile()
    {
        Track one = track();
        QCOMPARE(Mpris::title(one), textWith("Voice message from {}", "Ana"));
        one.outgoing = true;
        QCOMPARE(Mpris::title(one), text("Voice message"));
        one = track();
        one.who.clear();
        QCOMPARE(Mpris::title(one), text("Voice message"));
        one = track();
        one.voice = false;
        one.file = "Song.ogg";
        QCOMPARE(Mpris::title(one), "Song.ogg");
    }

    // Letters, digits and _ are all that a path may have.
    void anyMessageHasAPathOfItsOwn()
    {
        Track one = track();
        QCOMPARE(Mpris::pathOf(one), "/app/confluence/track/twa_2d1_0a52155_40s_2ewhatsapp_2enet_0a3EB0C7");
        QSet<QString> seen;
        for (const char *id : {"", "$abc:example.org", "_24", "$", "ñ", "a b", "a_b", "a/b"}) {
            one.message = QString::fromUtf8(id);
            const QString path = Mpris::pathOf(one);
            QVERIFY(QRegularExpression("^/app/confluence/track/t[A-Za-z0-9_]+$").match(path).hasMatch());
            QVERIFY2(!seen.contains(path), id);
            seen.insert(path);
        }
    }

    void theProgramSaysWhoItIs()
    {
        Link link;
        Accounts accounts(&link);
        ChatList chats(&link, &accounts);
        Transfers transfers(&link);
        Settings settings(&link);
        Conversation chat(&link, &accounts, &chats, &transfers);
        Calls calls(&link);
        Recorder recorder(&chats, &chat, &calls);
        Player player(&link, &chat, &settings, &calls, &recorder);
        Mpris mpris(&player);
        const auto *root = mpris.findChild<MprisRoot *>();
        QVERIFY(root);
        QCOMPARE(root->identity(), "Confluence");
        QCOMPARE(root->desktopEntry(), "app.confluence.Confluence");
        QVERIFY(root->canRaise() && !root->canQuit() && !root->hasTrackList());
        QSignalSpy raised(&mpris, &Mpris::raised);
        QVERIFY(QMetaObject::invokeMethod(mpris.findChild<MprisRoot *>(), "Raise"));
        QCOMPARE(raised.size(), 1);
        // With nothing to play, what is asked of it does nothing.
        auto *playing = mpris.findChild<MprisPlayer *>();
        QCOMPARE(playing->status(), "Stopped");
        for (const char *method : {"Next", "Previous", "Pause", "PlayPause", "Stop", "Play"})
            QVERIFY(QMetaObject::invokeMethod(playing, method));
        playing->Seek(1'000'000);
        playing->SetPosition(QDBusObjectPath(Mpris::pathOf({})), 0);
        playing->setRate(1.4);
        QCOMPARE(playing->rate(), 1.5);
        playing->setRate(-1);
        QCOMPARE(playing->rate(), 1.5);
        QCOMPARE(playing->position(), 0);
    }

    // With its window closed, the program is there for as long as it plays.
    void aClosedWindowIsHiddenOnlyWhileSomethingPlays()
    {
        using Unseen = Background::Unseen;
        QCOMPARE(Background::unseen({}), Unseen::Ends);
        PlayState now = state();
        QCOMPARE(Background::unseen(now), Unseen::Stays);
        now.waiting = true;
        QCOMPARE(Background::unseen(now), Unseen::Stays);
        now.playing = false;
        QCOMPARE(Background::unseen(now), Unseen::Waits);
    }
};

CONFLUENCE_TEST(MprisTest, "mpris")
#include "mpris.moc"
