// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#pragma once
#include <QObject>
#include <QPointF>
#include <QRectF>

// The bar that stands beside the bubble under the pointer, where there is a
// mouse. `Hover` in QML.
class Hover : public QObject
{
    Q_OBJECT
    Q_PROPERTY(int height READ height CONSTANT)

public:
    static constexpr int HEIGHT = 32;
    // Between the bubble and the bar.
    static constexpr int GAP = 6;

    using QObject::QObject;
    int height() const { return HEIGHT; }

    // Where a bar as wide as `bar` goes: beside the bubble, where the list goes
    // on, or over its corner when there is no room. `width` is that of the
    // list.
    Q_INVOKABLE static QPointF spot(const QRectF &bubble, bool ours, qreal bar, qreal width);
    // Whether a point is on the bubble, or on the way from it to the bar.
    Q_INVOKABLE static bool isAbout(const QRectF &bubble, const QRectF &bar, qreal x, qreal y);
};
