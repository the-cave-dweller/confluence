// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#include "Reel.h"

#include <QHash>
#include <QImageReader>
#include <QPromise>
#include <QQuickWindow>
#include <QSGImageNode>
#include <QThreadPool>
#include <algorithm>

namespace {

// Nothing is as short as this on purpose: browsers take it for a tenth of a
// second.
constexpr int NO_TIME_MS = 10;
// One that is this late, as after the computer slept, goes on from where it is.
constexpr int LATE_MS = 1000;

} // namespace

void Reel::Cut::add(const QImage &picture, int stays)
{
    if (takes()) {
        shots_.append({picture, 0});
        // By the time each was due, so that one that comes a little late does not
        // make all the others late.
        due_ = std::max(due_, time_ - step_ / 2) + step_;
    }
    shots_.last().stays += stays;
    time_ += stays;
    if (shots_.size() <= MOST)
        return;
    step_ += STEP_MS;
    time_ = due_ = 0;
    for (const Shot &shot : std::exchange(shots_, {}))
        add(shot.picture, shot.stays);
}

QList<Reel::Shot> Reel::Cut::done()
{
    // What is left of the last one may be too short.
    if (shots_.size() > 1 && shots_.last().stays < step_ / 2) {
        const int left = shots_.takeLast().stays;
        shots_.last().stays += left;
    }
    return std::exchange(shots_, {});
}

QList<Reel::Shot> Reel::read(const QString &path, const std::function<bool()> &isGivenUp)
{
    QImageReader reader(path);
    reader.setDecideFormatFromContent(true);
    Cut cut;
    // Each one is made of the one before it, so all of them are read.
    while (reader.canRead() && !(isGivenUp && isGivenUp())) {
        QImage picture = reader.read();
        if (picture.isNull())
            break;
        if (cut.takes()) {
            if (std::max(picture.width(), picture.height()) > SIDE)
                picture = picture.scaled(picture.size().scaled(SIDE, SIDE, Qt::KeepAspectRatio).expandedTo({1, 1}), Qt::IgnoreAspectRatio, Qt::SmoothTransformation);
            picture.convertTo(QImage::Format_ARGB32_Premultiplied);
        }
        const int stays = reader.nextImageDelay();
        cut.add(picture, stays > NO_TIME_MS ? stays : 100);
    }
    return cut.done();
}

std::shared_ptr<Reel> Reel::of(const QString &path)
{
    static QHash<QString, std::weak_ptr<Reel>> all;
    if (const std::shared_ptr<Reel> reel = all.value(path).lock())
        return reel;
    all.removeIf([](const auto &one) { return one.value().expired(); });
    const std::shared_ptr<Reel> reel(new Reel(path));
    all.insert(path, reel);
    return reel;
}

Reel::Reel(const QString &path)
{
    QPromise<QList<Shot>> promise;
    reading_ = promise.future();
    reading_.then(this, [this](const QList<Shot> &shots) {
        shots_ = shots;
        Q_EMIT came();
    });
    QThreadPool::globalInstance()->start([promise = std::move(promise), path]() mutable {
        promise.start();
        if (!promise.isCanceled())
            promise.addResult(read(path, [&promise] { return promise.isCanceled(); }));
        promise.finish();
    });
}

Reel::~Reel()
{
    reading_.cancel();
}

ReelItem::ReelItem(QQuickItem *parent)
    : QQuickItem(parent)
{
    setFlag(ItemHasContents);
    timer_.setSingleShot(true);
    timer_.setTimerType(Qt::PreciseTimer);
    connect(&timer_, &QTimer::timeout, this, &ReelItem::next);
}

void ReelItem::setPath(const QString &path)
{
    if (path == path_)
        return;
    path_ = path;
    if (reel_)
        reel_->disconnect(this);
    timer_.stop();
    reel_ = path.isEmpty() ? nullptr : Reel::of(path);
    if (reel_)
        connect(reel_.get(), &Reel::came, this, &ReelItem::begin);
    Q_EMIT pathChanged();
    begin();
}

void ReelItem::begin()
{
    shot_ = 0;
    fresh_ = true;
    if (drawn()) {
        clock_.start();
        due_ = reel_->shots()[0].stays;
        timer_.start(int(due_));
    }
    update();
    Q_EMIT shotChanged();
    Q_EMIT drawnChanged();
}

void ReelItem::next()
{
    const QList<Reel::Shot> &shots = reel_->shots();
    if (clock_.elapsed() > due_ + LATE_MS) {
        clock_.start();
        due_ = 0;
    }
    bool again = false;
    // Those whose time is over by now are not shown.
    do {
        shot_ = (shot_ + 1) % int(shots.size());
        again |= shot_ == 0;
        due_ += shots[shot_].stays;
    } while (due_ <= clock_.elapsed());
    timer_.start(int(due_ - clock_.elapsed()));
    fresh_ = true;
    update();
    Q_EMIT shotChanged();
    // It may be the last one that is asked of it.
    if (again)
        Q_EMIT turned();
}

QSGNode *ReelItem::updatePaintNode(QSGNode *node, UpdatePaintNodeData *)
{
    auto *image = static_cast<QSGImageNode *>(node);
    if (!drawn() || width() <= 0 || height() <= 0) {
        delete image;
        return nullptr;
    }
    const QImage &picture = reel_->shots()[shot_].picture;
    if (!image) {
        image = window()->createImageNode();
        image->setOwnsTexture(true);
        image->setFiltering(QSGTexture::Linear);
        fresh_ = true;
    }
    if (std::exchange(fresh_, false))
        image->setTexture(window()->createTextureFromImage(picture));
    const QSizeF fit = QSizeF(picture.size()).scaled(size(), Qt::KeepAspectRatio);
    image->setRect(QRectF(QPointF((width() - fit.width()) / 2, (height() - fit.height()) / 2), fit));
    return image;
}
