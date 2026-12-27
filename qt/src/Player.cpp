// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#include "Player.h"

#include "Audio.h"
#include "Calls.h"
#include "Conversation.h"
#include "Explain.h"
#include "Film.h"
#include "Link.h"
#include "Log.h"
#include "Media.h"
#include "Settings.h"
#include "Texts.h"

#include <QAudioBufferOutput>
#include <QAudioOutput>
#include <QFile>
#include <QJsonArray>
#include <QMediaPlayer>
#include <QUrl>

namespace {

constexpr int REPORT_MS = 200;
// How often the sound follows a finger.
constexpr int FOLLOW_MS = 150;
// Nearer to its end no track is ever put: a player that has nothing left to
// play does not always tell that it is over.
constexpr int REST_MS = 100;
// The last page of an Ogg file, as long as most programs make them. FFmpeg, once
// it has read the file to its end, does not find its way back into that page and
// says that it is over. A file that was just opened has no such trouble.
constexpr int PAGE_MS = 1000;
// Up to here `previous` goes to the one before.
constexpr int RESTART_MS = 3000;

} // namespace

qreal PlayState::fraction() const
{
    return length <= 0 ? 0 : std::clamp(qreal(position) / qreal(length), 0.0, 1.0);
}

QString PlayState::title() const
{
    if (!track)
        return {};
    return track->who.isEmpty() ? track->label() : track->who + QStringLiteral(" · ") + track->label();
}

QString PlayState::times() const
{
    return waiting ? text("Downloading…") : media::clock(position) + QStringLiteral(" / ") + media::clock(length);
}

Player::Player(Link *link, Conversation *chat, Settings *settings, Calls *calls, Recorder *recorder, QObject *parent)
    : QObject(parent)
    , link_(link)
    , conversation_(chat)
    , settings_(settings)
    , recorder_(recorder)
{
    tick_.setInterval(REPORT_MS);
    connect(&tick_, &QTimer::timeout, this, [this] {
        if (opening_ || held_.isValid())
            return;
        state_.position = position();
        Q_EMIT moved();
    });
    connect(link, &Link::event, this, &Player::hear);
    connect(chat, &Conversation::renamed, this, &Player::renamed);
    connect(chat, &Conversation::renumbered, this, &Player::hear);
    connect(settings, &Settings::changed, this, [this] {
        if (const int speed = settings_->value(QStringLiteral("playback.speed")).toInt(); speed > 0)
            setSpeed(speed);
        // They are gone while the daemon is away, and what it said still holds.
        if (const QVariant goesOn = settings_->value(QStringLiteral("playback.continue_next")); goesOn.isValid())
            goesOn_ = goesOn.toBool();
    });
    // A call that rings or starts, and a recording, are not to be mixed with
    // what plays.
    connect(calls, &Calls::begins, this, &Player::pause);
    connect(recorder, &Recorder::changed, this, [this] {
        if (recorder_->active())
            pause();
    });
    connect(recorder, &Recorder::hushed, this, [this] {
        if (take())
            stop();
    });
}

Player::~Player()
{
    close();
}

PlayState Player::told() const
{
    if (!take())
        return state_;
    PlayState nothing;
    nothing.speed = state_.speed;
    return nothing;
}

QString Player::speedText() const
{
    return speed::label(state_.speed, decimalMark());
}

qint64 Player::position() const
{
    const bool sounds = engine_ && !opening_ && !held_.isValid();
    return sounds ? engine_->position() : state_.position;
}

void Player::note(qint64 position)
{
    noted_ = position;
    since_.start();
}

qreal Player::reached(qreal shown) const
{
    const bool sounds = state_.playing && !state_.waiting && engine_ && !opening_ && !held_.isValid() && since_.isValid();
    if (!sounds)
        return state_.fraction();
    return Playhead{double(noted_), double(state_.length), double(since_.elapsed()), state_.speed / 100.0, true}.after(shown);
}

void Player::tell()
{
    note(position());
    state_.more = !queue_.empty();
    if (state_.playing && !state_.waiting)
        tick_.start();
    else
        tick_.stop();
    Q_EMIT changed();
    Q_EMIT moved();
}

// Notes that the user started something, so that what was asked for before
// does not come in between.
int Player::wish()
{
    wanted_.reset();
    return ++wishes_;
}

void Player::play(const QString &message, qreal from, MediaList *of)
{
    const QList<QJsonObject> messages = of ? of->since(message) : conversation_->since(message);
    const auto track = messages.isEmpty() ? std::nullopt : Track::of(messages.first());
    if (!track)
        return;
    const int wish = this->wish();
    told_ = false;
    if (broken_.removeOne(track->name()))
        Q_EMIT brokenChanged();
    const Queue queue(messages);
    if (track->here()) {
        past_.clear();
        queue_ = queue;
        load(*track, from, true);
        return;
    }
    wanted_ = Wanted{*track, queue, from};
    bring(*track, [this, wish] { return wish == wishes_ && wanted_ ? &wanted_->track : nullptr; }, [this](const QString &error) {
        const Wanted wanted = *std::exchange(wanted_, {});
        if (!error.isEmpty()) {
            if (!media::isSilent(error))
                Q_EMIT toast(explain(error, "Could not download"));
            return;
        }
        past_.clear();
        queue_ = wanted.queue;
        load(wanted.track, wanted.from, true);
    });
}

void Player::listen(qreal from)
{
    const auto track = recorder_->soFar();
    if (!track)
        return;
    wish();
    told_ = false;
    past_.clear();
    queue_ = {};
    load(*track, from, true);
}

// Fetches the file of a track. `mine` gives the track as it is known by then,
// or nothing once it is no longer wanted; `done` gets what went wrong.
void Player::bring(const Track &track, const std::function<Track *()> &mine, const std::function<void(const QString &)> &done)
{
    conversation_->bring(track.chat, track.message, [this, mine, done, time = track.time](const QString &error) {
        const Track *known = mine();
        if (!known)
            return;
        if (!error.isEmpty() || known->here()) {
            done(error);
            return;
        }
        // The daemon sends answers and events in no order: the message with
        // its file may still be on its way, and its store has it already.
        // Messages of one time always share a page, however short it is.
        const QJsonObject page{{"method", "get_messages"}, {"account", known->chat.first}, {"chat", known->chat.second}, {"before", time + 1}, {"limit", 1}};
        link_->request(page, this, [mine, done](const QJsonObject &reply, const QString &problem) {
            Track *track = mine();
            if (!track)
                return;
            const QJsonArray messages = reply["messages"].toArray();
            for (const QJsonValue &message : messages)
                track->refresh(message.toObject());
            done(!problem.isEmpty() ? problem : track->here() ? QString() : QStringLiteral("Could not download"));
        });
    });
}

// Opens the file of a track. It starts once that is done.
void Player::load(const Track &track, qreal from, bool playing)
{
    ++turn_;
    held_.invalidate();
    begun_ = false;
    opening_ = std::clamp(from, 0.0, 1.0);
    state_.track = track;
    state_.playing = playing;
    state_.waiting = false;
    state_.length = track.length;
    state_.position = qint64(double(track.length) * *opening_);
    open();
    tell();
}

void Player::open()
{
    close();
    engine_ = std::make_unique<QMediaPlayer>();
    if (hasSound()) {
        if (!sound_)
            sound_ = std::make_unique<QAudioOutput>();
        engine_->setAudioOutput(sound_.get());
    } else {
        // Without anything that takes the sound it would never end.
        if (!nowhere_)
            nowhere_ = std::make_unique<QAudioBufferOutput>();
        engine_->setAudioBufferOutput(nowhere_.get());
    }
#if QT_VERSION >= QT_VERSION_CHECK(6, 10, 0)
    // The pitch of a voice that is played faster. Before, it sounds higher.
    engine_->setPitchCompensation(true);
#endif
    // Later, and only while it is still this track: none of these may do away
    // with what is calling.
    const auto mine = [this, turn = turn_](auto then) {
        QMetaObject::invokeMethod(this, [this, turn, then] {
            if (turn == turn_)
                then();
        }, Qt::QueuedConnection);
    };
    connect(engine_.get(), &QMediaPlayer::mediaStatusChanged, this, [this, mine](QMediaPlayer::MediaStatus status) {
        if (status == QMediaPlayer::LoadedMedia || status == QMediaPlayer::BufferedMedia)
            mine([this] { opened(); });
        else if (status == QMediaPlayer::EndOfMedia)
            mine([this] {
                // Not under a finger, nor when it was moved back meanwhile.
                if (!held_.isValid() && engine_->mediaStatus() == QMediaPlayer::EndOfMedia)
                    ended();
            });
    });
    connect(engine_.get(), &QMediaPlayer::positionChanged, this, &Player::note);
    connect(engine_.get(), &QMediaPlayer::errorOccurred, this, [this, mine](QMediaPlayer::Error, const QString &why) { mine([this, why] { fail(why); }); });
    engine_->setSource(QUrl::fromLocalFile(state_.track->path));
}

// Opens the file of now once more and goes on from another part of it.
void Player::openAt(qreal fraction)
{
    ++turn_;
    opening_ = fraction;
    open();
}

// The position in milliseconds of a part of the length, with something left to
// play after it.
qint64 Player::audible(qreal fraction) const
{
    return std::clamp<qint64>(qint64(double(state_.length) * fraction), 0, std::max<qint64>(0, state_.length - REST_MS));
}

// The file is open: goes to where it is to begin and starts.
void Player::opened()
{
    if (!opening_)
        return;
    if (!engine_->hasAudio()) {
        fail(QStringLiteral("there is no sound in it"));
        return;
    }
    const qreal from = *std::exchange(opening_, {});
    if (engine_->duration() > 0)
        state_.length = engine_->duration();
    state_.position = audible(from);
    engine_->setPlaybackRate(state_.speed / 100.0);
    if (from > 0)
        engine_->setPosition(state_.position);
    // One that was paused meanwhile stands ready, and nobody has heard any of
    // it.
    if (state_.playing) {
        engine_->play();
        started();
    } else {
        engine_->pause();
    }
    tell();
}

void Player::close()
{
    if (!engine_)
        return;
    // What still comes would call back into what is already gone.
    engine_->disconnect(this);
    engine_.reset();
}

// Tells the daemon, once, that the track of now is being listened to.
void Player::started()
{
    if (std::exchange(begun_, true) || take())
        return;
    Track &track = *state_.track;
    // Its age counts from its last use, not from its download.
    conversation_->use(track.chat, track.message);
    if (track.unheard && link_->has(QStringLiteral("played"))) {
        track.unheard = false;
        link_->send({{"method", "mark_played"}, {"account", track.chat.first}, {"chat", track.chat.second}, {"message", track.message}});
    }
}

void Player::seek(qreal fraction, bool held)
{
    if (!state_.track || state_.waiting)
        return;
    fraction = std::clamp(fraction, 0.0, 1.0);
    state_.position = qint64(double(state_.length) * fraction);
    if (opening_) {
        // Its file is not open yet: that is where it will begin.
        opening_ = fraction;
    } else if (!held && state_.position > state_.length - PAGE_MS && QFile::exists(state_.track->path)) {
        openAt(fraction);
    } else if (!held || !held_.isValid() || held_.elapsed() >= FOLLOW_MS) {
        follow(audible(fraction));
        held_.start();
    }
    if (!held)
        held_.invalidate();
    else if (!held_.isValid())
        held_.start();
    note(state_.position);
    Q_EMIT moved();
    if (!held)
        Q_EMIT jumped();
}

// Has the sound go on from a position, also after it came to its end under a
// finger.
void Player::follow(qint64 to)
{
    engine_->setPosition(to);
    if (state_.playing && engine_->playbackState() != QMediaPlayer::PlayingState)
        engine_->play();
}

void Player::letGo()
{
    if (held_.isValid())
        seek(state_.fraction());
}

void Player::seekTo(qint64 to)
{
    if (state_.length <= 0)
        return;
    if (to > state_.length)
        next();
    else
        seek(double(std::max<qint64>(to, 0)) / double(state_.length));
}

void Player::toggle()
{
    if (state_.playing)
        pause();
    else
        resume();
}

void Player::resume()
{
    setPlaying(true);
}

void Player::pause()
{
    wish();
    setPlaying(false);
}

void Player::setPlaying(bool playing)
{
    if (!state_.track || state_.playing == playing)
        return;
    state_.playing = playing;
    if (playing)
        wish();
    // While its file is on its way or being opened there is nothing to stop
    // yet: it starts, or does not, when that is done.
    if (!state_.waiting && !opening_) {
        if (playing) {
            engine_->play();
            started();
        } else {
            engine_->pause();
            state_.position = engine_->position();
        }
    }
    tell();
}

void Player::stop()
{
    wish();
    unload();
}

void Player::unload()
{
    if (!state_.track)
        return;
    ++turn_;
    close();
    held_.invalidate();
    opening_.reset();
    queue_ = {};
    past_.clear();
    const int speed = state_.speed;
    state_ = {};
    state_.speed = speed;
    tell();
}

// The track came to its end.
void Player::ended()
{
    if (state_.track->voice && goesOn_)
        next();
    else
        unload();
}

// The track cannot be played: says so once, marks it and goes on.
void Player::fail(const QString &why)
{
    // Without its name, which tells whose it is.
    qCWarning(LOG) << "[audio] cannot play:" << why;
    if (const QString name = track(); !name.isEmpty() && !broken_.contains(name)) {
        broken_.append(name);
        Q_EMIT brokenChanged();
    }
    if (!std::exchange(told_, true))
        Q_EMIT toast(text("Could not play the audio"));
    ended();
}

void Player::next()
{
    const auto track = queue_.next();
    if (!track) {
        unload();
        return;
    }
    if (state_.track)
        past_.append(*state_.track);
    go(*track);
}

void Player::previous()
{
    if (!state_.track)
        return;
    if (position() > RESTART_MS || past_.isEmpty()) {
        seek(0);
        return;
    }
    queue_.putFirst(*state_.track);
    go(past_.takeLast());
}

// Plays a track of the queue. One that is not here is fetched while the player
// waits; when it does not come, whatever the reason, the one after it is next.
void Player::go(const Track &track)
{
    if (track.here()) {
        load(track, 0, true);
        return;
    }
    ++turn_;
    close();
    held_.invalidate();
    opening_.reset();
    state_.track = track;
    state_.playing = state_.waiting = true;
    state_.position = 0;
    state_.length = track.length;
    tell();
    bring(track, [this, turn = turn_] { return turn == turn_ && state_.track ? &*state_.track : nullptr; }, [this](const QString &error) {
        if (error.isEmpty()) {
            load(Track(*state_.track), 0, state_.playing);
            return;
        }
        qCInfo(LOG) << "[audio] the next voice message did not come:" << error;
        ended();
    });
}

void Player::cycleSpeed()
{
    chooseSpeed(speed::next(state_.speed));
}

void Player::chooseSpeed(int speed)
{
    setSpeed(speed);
    // An older daemon keeps none.
    if (settings_->known())
        settings_->set(QStringLiteral("playback.speed"), state_.speed);
}

// At once, and for every later track.
void Player::setSpeed(int speed)
{
    speed = speed::nearest(speed);
    if (speed == state_.speed)
        return;
    state_.speed = speed;
    if (engine_ && !opening_)
        engine_->setPlaybackRate(speed / 100.0);
    tell();
}

// A conversation has another id, and with it all that is played of it.
void Player::renamed(const ChatKey &old, const ChatKey &now)
{
    if (wanted_) {
        wanted_->track.renamed(old, now);
        wanted_->queue.renamed(old, now);
    }
    queue_.renamed(old, now);
    for (Track &track : past_)
        track.renamed(old, now);
    if (state_.track)
        state_.track->renamed(old, now);
    const auto begins = [](const ChatKey &chat) { return chat.first + QLatin1Char('\n') + chat.second + QLatin1Char('\n'); };
    const QString before = begins(old);
    for (QString &name : broken_)
        if (name.startsWith(before))
            name.replace(0, before.size(), begins(now));
    Q_EMIT brokenChanged();
    tell();
}

// Takes in what the daemon reports about messages: files that came, voice
// messages to play later.
void Player::hear(const QJsonObject &event)
{
    const QString kind = event["event"].toString();
    const ChatKey of(event["account"].toString(), event["chat"].toString());
    if (kind == QLatin1String("messages")) {
        const QJsonArray messages = event["messages"].toArray();
        const auto take = [&](Track &track, Queue &queue) {
            for (const QJsonValue &message : messages) {
                track.refresh(message.toObject());
                if (track.voice)
                    queue.take(message.toObject(), track);
            }
        };
        if (wanted_ && wanted_->track.chat == of)
            take(wanted_->track, wanted_->queue);
        if (state_.track && state_.track->chat == of) {
            take(*state_.track, queue_);
            tell();
        }
    } else if (kind == QLatin1String("message_removed") && state_.track && state_.track->chat == of) {
        // The one that plays goes on to its end.
        queue_.forget(event["message"].toString());
        tell();
    }
}
