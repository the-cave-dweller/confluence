// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#include "Items.h"

#include "Calls.h"

#include <QPainter>
#include <cmath>

WaveformItem::WaveformItem(QQuickItem *parent)
    : QQuickPaintedItem(parent)
{
    connect(this, &WaveformItem::repaint, this, [this] { update(); });
}

void WaveformItem::paint(QPainter *painter)
{
    const qsizetype count = samples_.isEmpty() ? 32 : samples_.size();
    const qreal step = width() / count;
    painter->setRenderHint(QPainter::Antialiasing);
    painter->setPen(Qt::NoPen);
    for (qsizetype i = 0; i < count; ++i) {
        const qreal value = samples_.isEmpty() ? 30 : samples_[i].toReal();
        const qreal tall = std::max(2.0, height() * std::min(1.0, value / 100));
        QColor color = color_;
        color.setAlphaF((i + 0.5) / count <= progress_ ? 1.0f : 0.35f);
        painter->setBrush(color);
        const qreal wide = std::max(1.0, step - 1);
        painter->drawRoundedRect(QRectF(i * step, (height() - tall) / 2, wide, tall), wide / 2, wide / 2);
    }
}

RingItem::RingItem(QQuickItem *parent)
    : QQuickPaintedItem(parent)
{
    connect(this, &RingItem::repaint, this, [this] { update(); });
}

void RingItem::paint(QPainter *painter)
{
    const qreal edge = thickness_ / 2, side = std::min(width(), height()) - thickness_;
    const QRectF circle((width() - side) / 2, (height() - side) / 2, side, side);
    if (side <= edge)
        return;
    painter->setRenderHint(QPainter::Antialiasing);
    QColor track = color_;
    track.setAlphaF(color_.alphaF() * 0.25f);
    painter->setPen(QPen(track, thickness_));
    painter->drawEllipse(circle);
    painter->setPen(QPen(color_, thickness_, Qt::SolidLine, Qt::RoundCap));
    // From the top, clockwise, in sixteenths of a degree. Never quite nothing:
    // it has begun.
    const qreal part = progress_ < 0 ? 0.25 : std::clamp<qreal>(progress_, 0.02, 1);
    painter->drawArc(circle, 90 * 16, -int(part * 360 * 16));
}

void QrItem::setText(const QString &text)
{
    if (text == text_)
        return;
    text_ = text;
    code_ = QrCode::of(text.toUtf8());
    Q_EMIT textChanged();
    update();
}

void QrItem::paint(QPainter *painter)
{
    painter->fillRect(boundingRect(), Qt::white);
    if (!valid())
        return;
    // Four modules of quiet zone, as scanners expect.
    const int total = code_.side + 8;
    const qreal side = std::max(1.0, std::floor(std::min(width(), height()) / total));
    const QPointF from((width() - side * total) / 2 + 4 * side, (height() - side * total) / 2 + 4 * side);
    for (int y = 0; y < code_.side; ++y)
        for (int x = 0; x < code_.side; ++x)
            if (code_.dark[y * code_.side + x])
                painter->fillRect(QRectF(from.x() + x * side, from.y() + y * side, side, side), Qt::black);
}

VideoItem::VideoItem(QQuickItem *parent)
    : QQuickPaintedItem(parent)
{
    if (!calls_)
        return;
    connect(calls_, &Calls::remotePicture, this, [this](const QImage &picture) { take(false, picture); });
    connect(calls_, &Calls::localPicture, this, [this](const QImage &picture) { take(true, picture); });
}

void VideoItem::take(bool local, const QImage &picture)
{
    if (local != local_)
        return;
    picture_ = picture;
    update();
}

void VideoItem::paint(QPainter *painter)
{
    painter->fillRect(boundingRect(), Qt::black);
    if (picture_.isNull())
        return;
    // The small one fills its corner; the large one shows whole.
    const QSizeF fit = QSizeF(picture_.size()).scaled(size(), local_ ? Qt::KeepAspectRatioByExpanding : Qt::KeepAspectRatio);
    painter->setRenderHint(QPainter::SmoothPixmapTransform);
    painter->setClipRect(boundingRect());
    painter->drawImage(QRectF(QPointF((width() - fit.width()) / 2, (height() - fit.height()) / 2), fit), picture_);
}
