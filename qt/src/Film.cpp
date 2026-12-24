// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#include "Film.h"

#include "Log.h"

#include <QAudioOutput>
#include <QMediaPlayer>
#include <QQuickWindow>
#include <QSGImageNode>
#include <QUrl>
#include <QVideoFrame>
#include <QVideoSink>

bool hasSound()
{
    return qEnvironmentVariable("CONFLUENCE_AUDIO_SINK").trimmed().isEmpty();
}

FilmItem::FilmItem(QQuickItem *parent)
    : QQuickItem(parent)
    , sink_(std::make_unique<QVideoSink>())
    , player_(std::make_unique<QMediaPlayer>())
{
    setFlag(ItemHasContents);
    player_->setVideoSink(sink_.get());
    if (hasSound()) {
        sound_ = std::make_unique<QAudioOutput>();
        player_->setAudioOutput(sound_.get());
    }
    // The frames may come from the thread that decodes them.
    connect(sink_.get(), &QVideoSink::videoFrameChanged, this, &FilmItem::take, Qt::QueuedConnection);
    connect(player_.get(), &QMediaPlayer::playbackStateChanged, this, &FilmItem::playingChanged);
    connect(player_.get(), &QMediaPlayer::durationChanged, this, &FilmItem::lengthChanged);
    connect(player_.get(), &QMediaPlayer::positionChanged, this, [this](qint64 position) {
        Q_EMIT positionChanged();
        // It goes on and there is nothing to see: never a black page.
        if (!drawn() && playing() && position - from_ > BLIND_MS)
            fail(Trouble::Other, QStringLiteral("no picture came"));
    });
    connect(player_.get(), &QMediaPlayer::mediaStatusChanged, this, [this](QMediaPlayer::MediaStatus status) {
        if (status == QMediaPlayer::LoadedMedia) {
            opened_ = true;
            if (!player_->hasVideo())
                fail(Trouble::Other, QStringLiteral("there is no video in it"));
        } else if (status == QMediaPlayer::EndOfMedia) {
            // After a jump there may have been none left. The next time it
            // plays from the start.
            if (!drawn() && from_ == 0)
                fail(Trouble::Other, QStringLiteral("it ended without a picture"));
            from_ = 0;
        }
    });
    connect(player_.get(), &QMediaPlayer::errorOccurred, this, [this](QMediaPlayer::Error error, const QString &why) {
        // It says the same of a file that it cannot read at all. A decoder is
        // looked for only once the file is open.
        fail(error == QMediaPlayer::FormatError && opened_ ? Trouble::Decoder : Trouble::Other, why);
    });
}

FilmItem::~FilmItem()
{
    // What still comes would call back into what is already gone.
    player_->disconnect(this);
    sink_->disconnect(this);
    player_.reset();
}

void FilmItem::setPath(const QString &path)
{
    if (path == path_)
        return;
    // First, as it calls the file open that it stops.
    player_->stop();
    path_ = path;
    picture_ = {};
    trouble_ = Trouble::None;
    fresh_ = true;
    opened_ = false;
    from_ = 0;
    player_->setSource(path.isEmpty() ? QUrl() : QUrl::fromLocalFile(path));
    Q_EMIT pathChanged();
    Q_EMIT drawnChanged();
    Q_EMIT troubleChanged();
    update();
}

bool FilmItem::playing() const
{
    return player_->playbackState() == QMediaPlayer::PlayingState;
}

qint64 FilmItem::position() const
{
    return player_->position();
}

qint64 FilmItem::length() const
{
    return player_->duration();
}

void FilmItem::setMuted(bool muted)
{
    if (muted == muted_)
        return;
    muted_ = muted;
    if (sound_)
        sound_->setMuted(muted);
    Q_EMIT mutedChanged();
}

void FilmItem::play()
{
    if (trouble_ == Trouble::None && !path_.isEmpty())
        player_->play();
}

void FilmItem::pause()
{
    player_->pause();
}

void FilmItem::seek(qint64 to)
{
    if (!player_->isSeekable())
        return;
    from_ = std::clamp<qint64>(to, 0, std::max<qint64>(0, player_->duration()));
    player_->setPosition(from_);
}

void FilmItem::take(const QVideoFrame &frame)
{
    // An empty one comes when it stops: the last picture stays.
    if (!frame.isValid())
        return;
    const QImage picture = frame.toImage();
    if (picture.isNull())
        return;
    const bool first = picture_.isNull();
    picture_ = picture;
    fresh_ = true;
    if (first)
        Q_EMIT drawnChanged();
    update();
}

void FilmItem::fail(Trouble trouble, const QString &why)
{
    if (trouble_ != Trouble::None)
        return;
    // Without its name, which tells whose it is.
    qCWarning(LOG) << "[video] cannot play:" << why;
    trouble_ = trouble;
    Q_EMIT troubleChanged();
    // Not from inside what the player reports; by then it may have another
    // file.
    QMetaObject::invokeMethod(this, [this] {
        if (trouble_ != Trouble::None)
            player_->stop();
    }, Qt::QueuedConnection);
}

QSGNode *FilmItem::updatePaintNode(QSGNode *node, UpdatePaintNodeData *)
{
    auto *image = static_cast<QSGImageNode *>(node);
    if (picture_.isNull() || width() <= 0 || height() <= 0) {
        delete image;
        return nullptr;
    }
    if (!image) {
        image = window()->createImageNode();
        image->setOwnsTexture(true);
        image->setFiltering(QSGTexture::Linear);
        fresh_ = true;
    }
    if (std::exchange(fresh_, false))
        image->setTexture(window()->createTextureFromImage(picture_, QQuickWindow::TextureIsOpaque));
    // Whole, with its proportions.
    const QSizeF fit = QSizeF(picture_.size()).scaled(size(), Qt::KeepAspectRatio);
    image->setRect(QRectF(QPointF((width() - fit.width()) / 2, (height() - fit.height()) / 2), fit));
    return image;
}
