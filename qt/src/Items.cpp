// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#include "Items.h"

#include "Calls.h"

#include <QPainter>
#include <QPainterPath>
#include <QQuickWindow>
#include <cmath>

DashesItem::DashesItem(QQuickItem *parent)
    : QQuickPaintedItem(parent)
{
    connect(this, &DashesItem::repaint, this, [this] { update(); });
}

void DashesItem::paint(QPainter *painter)
{
    constexpr qreal thickness = 2;
    QPen pen(color_, thickness);
    // In units of the thickness: 8 on, 6 off.
    pen.setDashPattern({4, 3});
    painter->setRenderHint(QPainter::Antialiasing);
    painter->setPen(pen);
    painter->drawRoundedRect(QRectF(thickness / 2, thickness / 2, width() - thickness, height() - thickness), radius_, radius_);
}

TailItem::TailItem(QQuickItem *parent)
    : QQuickPaintedItem(parent)
{
    setImplicitSize(WIDTH, HEIGHT);
    connect(this, &TailItem::repaint, this, [this] { update(); });
}

QPainterPath TailItem::shape(bool mine)
{
    QPainterPath path(QPointF(WIDTH, 0));
    path.cubicTo(WIDTH, HEIGHT * 0.55, WIDTH * 0.6, HEIGHT * 0.88, 0, HEIGHT);
    path.lineTo(WIDTH, HEIGHT);
    path.closeSubpath();
    return mine ? QTransform(-1, 0, 0, 1, WIDTH, 0).map(path) : path;
}

void TailItem::paint(QPainter *painter)
{
    painter->setRenderHint(QPainter::Antialiasing);
    painter->fillPath(shape(mine_), color_);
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
    // Scanners expect four modules without anything around it. What it lies on
    // is white too, and is about two of them.
    const int total = code_.side + 4;
    const qreal ratio = window() ? window()->effectiveDevicePixelRatio() : 1;
    const auto whole = [ratio](qreal length) { return std::floor(length * ratio) / ratio; };
    // As large as whole pixels of the screen let it be.
    const qreal side = std::max(1 / ratio, whole(std::min(width(), height()) / total));
    const QPointF from(whole((width() - side * code_.side) / 2), whole((height() - side * code_.side) / 2));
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
    const bool was = upright();
    picture_ = picture;
    if (upright() != was)
        Q_EMIT uprightChanged();
    update();
}

void VideoItem::paint(QPainter *painter)
{
    painter->setRenderHints(QPainter::SmoothPixmapTransform | QPainter::Antialiasing);
    painter->setPen(Qt::NoPen);
    painter->setBrush(Qt::black);
    painter->drawRoundedRect(boundingRect(), radius_, radius_);
    if (picture_.isNull())
        return;
    // The small one fills its corner; the large one shows whole.
    const QSizeF fit = QSizeF(picture_.size()).scaled(size(), local_ ? Qt::KeepAspectRatioByExpanding : Qt::KeepAspectRatio);
    const QPointF at((width() - fit.width()) / 2, (height() - fit.height()) / 2);
    QBrush brush(picture_);
    brush.setTransform(QTransform::fromTranslate(at.x(), at.y()).scale(fit.width() / picture_.width(), fit.height() / picture_.height()));
    painter->setBrush(brush);
    // The corners are those of the item, not of what is in it.
    QPainterPath around, seen;
    around.addRoundedRect(boundingRect(), radius_, radius_);
    seen.addRect(QRectF(at, fit));
    painter->drawPath(around.intersected(seen));
}
