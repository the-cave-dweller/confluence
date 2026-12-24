// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#pragma once
#include "Player.h"

#include <QDBusAbstractAdaptor>
#include <QDBusObjectPath>
#include <QObject>
#include <QStringList>
#include <QVariantMap>

class MprisPlayer;

// The player on the session bus, as MPRIS: media keys, headset buttons and the
// controls a shell shows on its lock screen. It is there only while something
// is loaded: a shell keeps a place for every player it finds.
class Mpris : public QObject
{
    Q_OBJECT
public:
    explicit Mpris(Player *player, QObject *parent = nullptr);

    // What the player interface says for a state of the player, apart from the
    // position, which is asked for and never told.
    static QVariantMap properties(const PlayState &state);
    // Those of `now` that are not the same in `before`.
    static QVariantMap changes(const QVariantMap &before, const QVariantMap &now);
    // Whose voice message it is, or the name of the file.
    static QString title(const Track &track);
    // The path that names a track: any text, in the letters a path may have.
    static QString pathOf(const std::optional<Track> &track);

Q_SIGNALS:
    // The window is asked for.
    void raised();

private:
    void follow();
    void appear();
    void withdraw();

    Player *player_;
    MprisPlayer *adaptor_;
    // While something is loaded, and what was said of it last.
    bool there_ = false;
    QVariantMap told_;
};

// Which program it is.
class MprisRoot : public QDBusAbstractAdaptor
{
    Q_OBJECT
    Q_CLASSINFO("D-Bus Interface", "org.mpris.MediaPlayer2")
    Q_PROPERTY(bool CanQuit READ canQuit)
    Q_PROPERTY(bool CanRaise READ canRaise)
    Q_PROPERTY(bool HasTrackList READ hasTrackList)
    Q_PROPERTY(QString Identity READ identity)
    Q_PROPERTY(QString DesktopEntry READ desktopEntry)
    Q_PROPERTY(QStringList SupportedUriSchemes READ nothing)
    Q_PROPERTY(QStringList SupportedMimeTypes READ nothing)

public:
    explicit MprisRoot(Mpris *mpris) : QDBusAbstractAdaptor(mpris), mpris_(mpris) {}
    bool canQuit() const { return false; }
    bool canRaise() const { return true; }
    bool hasTrackList() const { return false; }
    QString identity() const { return QStringLiteral("Confluence"); }
    QString desktopEntry() const { return QStringLiteral("app.confluence.Confluence"); }
    QStringList nothing() const { return {}; }

public Q_SLOTS:
    void Raise() { Q_EMIT mpris_->raised(); }
    // It says that it cannot.
    void Quit() {}

private:
    Mpris *mpris_;
};

// What it plays.
class MprisPlayer : public QDBusAbstractAdaptor
{
    Q_OBJECT
    Q_CLASSINFO("D-Bus Interface", "org.mpris.MediaPlayer2.Player")
    Q_PROPERTY(QString PlaybackStatus READ status)
    Q_PROPERTY(double Rate READ rate WRITE setRate)
    Q_PROPERTY(QVariantMap Metadata READ metadata)
    Q_PROPERTY(double Volume READ volume)
    Q_PROPERTY(qlonglong Position READ position)
    Q_PROPERTY(double MinimumRate READ minimumRate)
    Q_PROPERTY(double MaximumRate READ maximumRate)
    Q_PROPERTY(bool CanGoNext READ canGoNext)
    Q_PROPERTY(bool CanGoPrevious READ canGoPrevious)
    Q_PROPERTY(bool CanPlay READ canPlay)
    Q_PROPERTY(bool CanPause READ canPause)
    Q_PROPERTY(bool CanSeek READ canSeek)
    Q_PROPERTY(bool CanControl READ canControl)

public:
    MprisPlayer(Mpris *mpris, Player *player) : QDBusAbstractAdaptor(mpris), player_(player) {}
    QString status() const { return says("PlaybackStatus").toString(); }
    double rate() const { return says("Rate").toDouble(); }
    void setRate(double rate);
    QVariantMap metadata() const { return says("Metadata").toMap(); }
    double volume() const { return says("Volume").toDouble(); }
    qlonglong position() const;
    double minimumRate() const { return says("MinimumRate").toDouble(); }
    double maximumRate() const { return says("MaximumRate").toDouble(); }
    bool canGoNext() const { return says("CanGoNext").toBool(); }
    bool canGoPrevious() const { return says("CanGoPrevious").toBool(); }
    bool canPlay() const { return says("CanPlay").toBool(); }
    bool canPause() const { return says("CanPause").toBool(); }
    bool canSeek() const { return says("CanSeek").toBool(); }
    bool canControl() const { return says("CanControl").toBool(); }

public Q_SLOTS:
    void Next() { player_->next(); }
    void Previous() { player_->previous(); }
    void Pause() { player_->pause(); }
    void PlayPause() { player_->toggle(); }
    void Stop() { player_->stop(); }
    void Play() { player_->resume(); }
    void Seek(qlonglong Offset);
    void SetPosition(const QDBusObjectPath &TrackId, qlonglong Position);
    // It plays what is in a conversation and nothing else.
    void OpenUri(const QString &) {}

Q_SIGNALS:
    void Seeked(qlonglong Position);

private:
    QVariant says(const char *name) const { return Mpris::properties(player_->state())[QLatin1String(name)]; }

    Player *player_;
};
