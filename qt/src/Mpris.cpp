// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#include "Mpris.h"

#include "Log.h"
#include "Texts.h"

#include <QDBusConnection>
#include <QDBusError>
#include <QDBusMessage>
#include <algorithm>
#include <cmath>

namespace {

const QString NAME = QStringLiteral("org.mpris.MediaPlayer2.confluence");
const QString PATH = QStringLiteral("/org/mpris/MediaPlayer2");

// It counts in millionths of a second.
qlonglong micros(qint64 ms)
{
    return ms * 1000;
}

} // namespace

Mpris::Mpris(Player *player, QObject *parent)
    : QObject(parent)
    , player_(player)
    , adaptor_(new MprisPlayer(this, player))
{
    new MprisRoot(this);
    if (!QDBusConnection::sessionBus().isConnected())
        return;
    // Later: what changes it may be a call from the bus, which has to be
    // answered from the object that this takes away.
    connect(player, &Player::changed, this, &Mpris::follow, Qt::QueuedConnection);
    connect(player, &Player::jumped, this, [this] {
        if (there_)
            Q_EMIT adaptor_->Seeked(micros(player_->state().position));
    });
}

QString Mpris::title(const Track &track)
{
    const bool named = !track.voice && !track.file.isEmpty();
    return track.outgoing || track.who.isEmpty() || named ? track.label() : textWith("Voice message from {}", track.who);
}

QString Mpris::pathOf(const std::optional<Track> &track)
{
    if (!track)
        return QStringLiteral("/org/mpris/MediaPlayer2/TrackList/NoTrack");
    QString path = QStringLiteral("/app/confluence/track/t");
    const QByteArray name = track->name().toUtf8();
    for (const char c : name) {
        if ((c >= 'a' && c <= 'z') || (c >= 'A' && c <= 'Z') || (c >= '0' && c <= '9'))
            path += QLatin1Char(c);
        else
            path += QStringLiteral("_%1").arg(uint(quint8(c)), 2, 16, QLatin1Char('0'));
    }
    return path;
}

QVariantMap Mpris::properties(const PlayState &state)
{
    const bool loaded = state.track.has_value();
    QVariantMap about{{QStringLiteral("mpris:trackid"), QVariant::fromValue(QDBusObjectPath(pathOf(state.track)))}};
    if (loaded) {
        about.insert(QStringLiteral("xesam:title"), title(*state.track));
        if (state.length > 0)
            about.insert(QStringLiteral("mpris:length"), micros(state.length));
    }
    return {
        {"PlaybackStatus", !loaded ? QStringLiteral("Stopped") : state.playing ? QStringLiteral("Playing") : QStringLiteral("Paused")},
        {"Rate", state.speed / 100.0},
        {"Metadata", about},
        {"Volume", 1.0},
        {"MinimumRate", 1.0},
        {"MaximumRate", 2.0},
        {"CanGoNext", state.more},
        {"CanGoPrevious", loaded},
        {"CanPlay", loaded},
        {"CanPause", loaded},
        // A file still on its way has no place to go to.
        {"CanSeek", loaded && !state.waiting && state.length > 0},
        {"CanControl", true},
    };
}

QVariantMap Mpris::changes(const QVariantMap &before, const QVariantMap &now)
{
    QVariantMap out;
    for (auto it = now.begin(); it != now.end(); ++it)
        if (before.value(it.key()) != it.value())
            out.insert(it.key(), it.value());
    return out;
}

void Mpris::follow()
{
    const PlayState state = player_->told();
    const QVariantMap before = std::exchange(told_, properties(state));
    if (!state.track) {
        withdraw();
    } else if (!there_) {
        // Whoever looks at the new name asks for everything.
        appear();
    } else if (const QVariantMap changed = changes(before, told_); !changed.isEmpty()) {
        QDBusMessage signal = QDBusMessage::createSignal(PATH, QStringLiteral("org.freedesktop.DBus.Properties"), QStringLiteral("PropertiesChanged"));
        signal << QStringLiteral("org.mpris.MediaPlayer2.Player") << changed << QStringList();
        QDBusConnection::sessionBus().send(signal);
    }
}

void Mpris::appear()
{
    QDBusConnection bus = QDBusConnection::sessionBus();
    if (!bus.registerObject(PATH, this))
        qCWarning(LOG) << "[mpris] the object is not on the bus";
    if (!bus.registerService(NAME))
        qCWarning(LOG) << "[mpris] the name is taken:" << bus.lastError().message();
    there_ = true;
}

void Mpris::withdraw()
{
    if (!std::exchange(there_, false))
        return;
    QDBusConnection bus = QDBusConnection::sessionBus();
    bus.unregisterService(NAME);
    bus.unregisterObject(PATH);
}

void MprisPlayer::setRate(double rate)
{
    // One not offered here becomes the closest that is.
    if (rate > 0)
        player_->chooseSpeed(int(std::lround(std::min(rate, 10.0) * 100)));
}

qlonglong MprisPlayer::position() const
{
    return micros(player_->position());
}

void MprisPlayer::Seek(qlonglong Offset)
{
    player_->seekTo(player_->position() + Offset / 1000);
}

void MprisPlayer::SetPosition(const QDBusObjectPath &TrackId, qlonglong Position)
{
    // One for a track that has ended meanwhile, or outside of it, is to be
    // ignored.
    const qint64 to = Position / 1000;
    const PlayState state = player_->told();
    if (state.track && TrackId.path() == Mpris::pathOf(state.track) && Position >= 0 && to <= state.length)
        player_->seekTo(to);
}
