// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#include "Hover.h"

#include <algorithm>
#include <cmath>

namespace {

// A bubble as low as this has the bar in the middle of its height.
constexpr qreal LOW = 48;

} // namespace

QPointF Hover::spot(const QRectF &bubble, bool ours, qreal bar, qreal width)
{
    const qreal beside = ours ? bubble.left() - GAP - bar : bubble.right() + GAP;
    if (beside >= 0 && beside + bar <= width)
        return {std::floor(beside), std::floor(bubble.height() <= LOW ? bubble.top() + (bubble.height() - HEIGHT) / 2 : bubble.top() + 4)};
    const qreal corner = ours ? bubble.left() + GAP : bubble.right() - GAP - bar;
    return {std::floor(std::clamp(corner, 0.0, std::max(width - bar, 0.0))), std::floor(bubble.top() - HEIGHT / 2)};
}

bool Hover::isAbout(const QRectF &bubble, const QRectF &bar, qreal x, qreal y)
{
    const auto on = [x, y](qreal left, qreal top, qreal right, qreal bottom) { return x >= left && x <= right && y >= top && y <= bottom; };
    if (on(bubble.left(), bubble.top(), bubble.right(), bubble.bottom()))
        return true;
    return !bar.isEmpty() && on(std::min(bar.left(), bubble.right()), bar.top(), std::max(bar.right(), bubble.left()), bar.bottom());
}
