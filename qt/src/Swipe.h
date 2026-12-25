// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#pragma once
#include <QObject>
#include <algorithm>
#include <cmath>

// `Swipe` in QML: a message is answered by pulling its bubble to the right.
class Swipe : public QObject
{
    Q_OBJECT
    Q_PROPERTY(int edge MEMBER EDGE CONSTANT)

public:
    using QObject::QObject;

    // Movement after which it is plain where the finger goes.
    static constexpr qreal CLAIM = 12;
    // How far the bubble goes, and from where on letting go answers it.
    static constexpr qreal LIMIT = 72, ANSWERS = 56;
    // The edge of the window is for going back.
    static constexpr int EDGE = 24;

    // Where a finger that went this far goes.
    enum Aim {
        Unclear,
        // To the right: it pulls.
        Pulls,
        // It scrolls, or something else.
        Elsewhere,
    };
    Q_ENUM(Aim)
    Q_INVOKABLE static Aim aim(qreal dx, qreal dy)
    {
        return std::hypot(dx, dy) < CLAIM ? Unclear : dx > 2 * std::abs(dy) ? Pulls : Elsewhere;
    }
    // How far the bubble is with the finger there. It starts from where it is
    // once it is plain that it is pulled.
    Q_INVOKABLE static qreal follows(qreal dx) { return std::clamp(dx - CLAIM, qreal(0), LIMIT); }
    Q_INVOKABLE static bool answers(qreal by) { return by >= ANSWERS; }
    // How much of the way there it is, from zero to one.
    Q_INVOKABLE static qreal part(qreal by) { return std::min(by / ANSWERS, qreal(1)); }
};
