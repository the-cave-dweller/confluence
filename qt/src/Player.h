// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#pragma once
#include "MediaList.h"
#include "Playhead.h"
#include "Track.h"

#include <QElapsedTimer>
#include <QObject>
#include <QStringList>
#include <QTimer>
#include <functional>
#include <memory>
#include <optional>

class Calls;
class Link;
class QAudioBufferOutput;
class QAudioOutput;
class QMediaPlayer;
class Recorder;
class Settings;

// What the player is doing.
struct PlayState {
    std::optional<Track> track;
    // It plays, or will as soon as the file has come.
    bool playing = false;
    // The file of the track is still being fetched.
    bool waiting = false;
    qint64 position = 0, length = 0;
    int speed = 100;
    // Another one follows.
    bool more = false;

    // How far it is, 0 to 1.
    qreal fraction() const;
    // Ana · Voice message
    QString title() const;
    // 0:03 / 0:07
    QString times() const;
};

// `Player` in QML: one for the whole program, whatever conversation is on
// screen, so starting a voice message or an audio file stops the one before.
// The voice messages after it follow by themselves. One whose file is not here
// is fetched, and plays when it comes unless the user went on to something
// else.
//
// With CONFLUENCE_AUDIO_SINK in the environment, which tests set, it opens no
// sound device: Qt cannot play into the GStreamer element the variable names,
// so it plays at the same pace into nothing.
class Player : public QObject
{
    Q_OBJECT
    // The one that is loaded: account, chat and message, a line each. Empty
    // when there is none, or only a recording that was not sent.
    Q_PROPERTY(QString track READ track NOTIFY changed)
    Q_PROPERTY(QString account READ account NOTIFY changed)
    Q_PROPERTY(QString chat READ chat NOTIFY changed)
    Q_PROPERTY(QString message READ message NOTIFY changed)
    Q_PROPERTY(QString title READ title NOTIFY changed)
    // What was recorded is loaded, to be heard before it is sent.
    Q_PROPERTY(bool take READ take NOTIFY changed)
    Q_PROPERTY(bool playing READ playing NOTIFY changed)
    Q_PROPERTY(bool waiting READ waiting NOTIFY changed)
    Q_PROPERTY(QString speed READ speedText NOTIFY changed)
    // These follow what is heard, a few times a second.
    Q_PROPERTY(qint64 position READ position NOTIFY moved)
    Q_PROPERTY(qreal fraction READ fraction NOTIFY moved)
    Q_PROPERTY(QString times READ times NOTIFY moved)
    // Those that could not be played, by the same name as `track`.
    Q_PROPERTY(QStringList broken READ broken NOTIFY brokenChanged)

public:
    Player(Link *link, Conversation *chat, Settings *settings, Calls *calls, Recorder *recorder, QObject *parent = nullptr);
    ~Player() override;

    const PlayState &state() const { return state_; }
    // The same for who is not in the conversation: a recording that was not sent
    // is no matter of theirs.
    PlayState told() const;
    bool take() const { return state_.track && state_.track->isTake(); }
    QString track() const { return state_.track && !take() ? state_.track->name() : QString(); }
    QString account() const { return state_.track ? state_.track->chat.first : QString(); }
    QString chat() const { return state_.track ? state_.track->chat.second : QString(); }
    QString message() const { return state_.track ? state_.track->message : QString(); }
    QString title() const { return state_.title(); }
    bool playing() const { return state_.playing; }
    bool waiting() const { return state_.waiting; }
    QString speedText() const;
    // Where it is right now, more exact than the last report.
    qint64 position() const;
    qreal fraction() const { return state_.fraction(); }
    QString times() const { return state_.times(); }
    QStringList broken() const { return broken_; }

    // The part that was played right now, worked out from the last report, when
    // `shown` is what a line says that shows it, and whether that line, so many
    // pixels wide, is due for another one after so many milliseconds.
    Q_INVOKABLE qreal reached(qreal shown) const;
    Q_INVOKABLE static bool isDue(qreal shown, qreal now, qreal width, qreal ms) { return Playhead::isDue(shown, now, width, ms); }

    // Plays a message of the conversation on screen from a part of its length,
    // and then the voice messages after it: the loaded ones, or those of a
    // list the message was found in.
    Q_INVOKABLE void play(const QString &message, qreal from = 0, MediaList *of = nullptr);
    // Plays what was recorded so far.
    Q_INVOKABLE void listen(qreal from = 0);
    Q_INVOKABLE void toggle();
    // Something else is to be heard. What is still on its way does not start
    // then, either.
    Q_INVOKABLE void pause();
    Q_INVOKABLE void resume();
    // Stops and lets go of the track.
    Q_INVOKABLE void stop();
    // Goes to a part of the length. While a finger holds the position (`held`)
    // the sound follows it only now and then, and the track does not end: that
    // is for the finger to say when it lets go.
    Q_INVOKABLE void seek(qreal fraction, bool held = false);
    // The finger is gone without having let go, as when the system takes it for
    // a gesture of its own: the sound goes on from where that was.
    Q_INVOKABLE void letGo();
    // To the next speed there is, which the daemon keeps.
    Q_INVOKABLE void cycleSpeed();
    void chooseSpeed(int speed);
    // Goes to a position in milliseconds; past the end, to what follows.
    void seekTo(qint64 to);
    // Goes on with the next voice message, or ends when there is none.
    void next();
    // Back to the start, or to the one before when it has just started.
    void previous();

Q_SIGNALS:
    void changed();
    void moved();
    // The position was changed, not only reached.
    void jumped();
    void brokenChanged();
    void toast(const QString &text);

private:
    // What the user asked to hear and has to be fetched first.
    struct Wanted {
        Track track;
        Queue queue;
        qreal from = 0;
    };
    int wish();
    void follow(qint64 to);
    void load(const Track &track, qreal from, bool playing);
    void go(const Track &track);
    void bring(const Track &track, const std::function<Track *()> &mine, const std::function<void(const QString &error)> &done);
    void open();
    void openAt(qreal fraction);
    void opened();
    qint64 audible(qreal fraction) const;
    void close();
    void started();
    void ended();
    void fail(const QString &why);
    void unload();
    void setPlaying(bool playing);
    void setSpeed(int speed);
    void hear(const QJsonObject &event);
    void renamed(const ChatKey &old, const ChatKey &now);
    void tell();
    // It is there now, and goes on from it.
    void note(qint64 position);

    Link *link_;
    Conversation *conversation_;
    Settings *settings_;
    Recorder *recorder_;
    // One of them takes the sound, the second one in tests.
    std::unique_ptr<QAudioOutput> sound_;
    std::unique_ptr<QAudioBufferOutput> nowhere_;
    // A new one for each track, so that nothing of the one before can come
    // from it.
    std::unique_ptr<QMediaPlayer> engine_;
    PlayState state_;
    Queue queue_;
    // What was played before the track of now, the latest last.
    QList<Track> past_;
    std::optional<Wanted> wanted_;
    // Goes up with everything the user starts: a file that comes after
    // something else was started is not played.
    int wishes_ = 0;
    // Goes up with every track, so that nothing late is taken for the one of
    // now.
    int turn_ = 0;
    // Where the track begins, as a part of its length, until its file is open.
    std::optional<qreal> opening_;
    // The daemon knows that the track of now is listened to.
    bool begun_ = false;
    // The user was told that something could not be played.
    bool told_ = false;
    // Since the sound last followed the finger; not valid without one.
    QElapsedTimer held_;
    // Where it was when that was last known, and since when.
    qint64 noted_ = 0;
    QElapsedTimer since_;
    // Whether the next one plays, as the daemon last said. It does while nobody
    // says otherwise.
    bool goesOn_ = true;
    QStringList broken_;
    QTimer tick_;
};
