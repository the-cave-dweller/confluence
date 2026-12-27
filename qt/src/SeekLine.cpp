// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#include "SeekLine.h"

#include <QPainter>
#include <algorithm>
#include <cmath>
#include <numbers>

namespace {

// Width of a bar, and the room to the next one.
constexpr qreal BAR = 3, GAP = 2;
// Height of the lowest and of the highest bar.
constexpr qreal LOW = 4, HIGH = 26;
// How strong what was not played yet is drawn.
constexpr qreal REST = 0.35;

} // namespace

SeekLine::SeekLine(QQuickItem *parent)
    : QQuickPaintedItem(parent)
{
    connect(this, &SeekLine::repaint, this, [this] { update(); });
}

int SeekLine::barCount(qreal width)
{
    return std::max(1, int(std::floor((width + GAP) / (BAR + GAP))));
}

QList<int> SeekLine::bars(const QList<int> &samples, int count)
{
    QList<int> out;
    const qsizetype n = samples.size();
    for (qsizetype i = 0; n > 0 && i < count; ++i) {
        const qsizetype from = std::min(i * n / count, n - 1);
        const qsizetype to = std::clamp(((i + 1) * n + count - 1) / count, from + 1, n);
        out.append(*std::max_element(samples.begin() + from, samples.begin() + to));
    }
    return out;
}

QList<int> SeekLine::latest(const QList<int> &samples, int count)
{
    return samples.last(std::min<qsizetype>(samples.size(), count));
}

QList<int> SeekLine::pattern(const QString &id)
{
    quint64 seed = 0xcbf29ce484222325;
    const QByteArray bytes = id.toUtf8();
    for (const char byte : bytes)
        seed = (seed ^ quint8(byte)) * 0x100000001b3;
    const auto phase = [](quint64 bits) { return qreal(bits & 0xff) / 255 * 2 * std::numbers::pi; };
    const qreal slow = phase(seed >> 8), quick = phase(seed >> 24);
    QList<int> out;
    for (int i = 0; i < 64; ++i) {
        // A step of xorshift for each roughens the hills a little.
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        const qreal rough = qreal(seed % 17) - 8;
        const qreal hills = 16 * std::sin(i * 0.21 + slow) + 9 * std::sin(i * 0.67 + quick);
        out.append(int(std::clamp(42 + hills + rough, 10.0, 80.0)));
    }
    return out;
}

qreal SeekLine::played(int bar, int count, qreal progress)
{
    return std::clamp(progress * count - bar, 0.0, 1.0);
}

qreal SeekLine::partAt(qreal x) const
{
    const qreal inset = plain_ ? INSET : 0, length = width() - 2 * inset;
    return length <= 0 ? 0 : std::clamp((x - inset) / length, 0.0, 1.0);
}

QColor SeekLine::shade(qreal alpha) const
{
    QColor out = color_;
    out.setAlphaF(float(color_.alphaF() * alpha));
    return out;
}

void SeekLine::paint(QPainter *painter)
{
    painter->setRenderHint(QPainter::Antialiasing);
    if (plain_)
        paintLine(painter);
    else
        paintBars(painter);
}

void SeekLine::paintBars(QPainter *painter) const
{
    QList<int> samples;
    for (const QVariant &sample : samples_)
        samples.append(sample.toInt());
    if (live_) {
        paintLive(painter, samples);
        return;
    }
    const int count = barCount(width());
    const QList<int> drawn = bars(samples.isEmpty() ? pattern(seed_) : samples, count);
    for (int i = 0; i < drawn.size(); ++i)
        paintBar(painter, i * (BAR + GAP), drawn[i], REST + (1 - REST) * played(i, count, progress_));
}

void SeekLine::paintLive(QPainter *painter, const QList<int> &samples) const
{
    const QList<int> drawn = latest(samples, barCount(width()));
    for (int i = 0; i < drawn.size(); ++i) {
        // How many came after it, less those that are still on their way.
        const qreal steps = drawn.size() - 1 - i - lag_;
        paintBar(painter, width() - BAR - steps * (BAR + GAP), drawn[i], 1, std::clamp(1 + steps, 0.0, 1.0));
    }
}

void SeekLine::paintBar(QPainter *painter, qreal x, int loud, qreal alpha, qreal grown) const
{
    const qreal tall = std::min(LOW + (HIGH - LOW) * std::clamp(loud, 0, 100) / 100 * grown, height());
    painter->setPen(Qt::NoPen);
    painter->setBrush(shade(alpha));
    painter->drawRoundedRect(QRectF(x, (height() - tall) / 2, BAR, tall), BAR / 2, BAR / 2);
}

void SeekLine::paintLine(QPainter *painter) const
{
    const qreal y = height() / 2, from = INSET, to = std::max(INSET, width() - INSET);
    const qreal at = from + (to - from) * std::clamp(progress_, 0.0, 1.0);
    const auto line = [&](qreal end, qreal alpha) {
        painter->setPen(QPen(shade(alpha), BAR, Qt::SolidLine, Qt::RoundCap));
        painter->drawLine(QPointF(from, y), QPointF(end, y));
    };
    line(to, REST);
    if (at > from)
        line(at, 1);
    if (knob_) {
        painter->setPen(Qt::NoPen);
        painter->setBrush(shade(1));
        const qreal size = KNOB * (1 + (HELD - 1) * std::clamp(swell_, 0.0, 1.0));
        painter->drawEllipse(QPointF(at, y), size, size);
    }
}
