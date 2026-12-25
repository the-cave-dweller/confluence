// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#include "Shades.h"

#include <algorithm>
#include <array>
#include <cmath>
#include <utility>

namespace {

// Contrast that a text needs to be read, and a sign to be made out.
constexpr qreal TEXT = 4.5, SIGN = 3.0;
// How strong black is as a text, and the time of a message.
constexpr qreal BLACK = 0.87, TIME = 0.75;

} // namespace

QColor shades::mix(const QColor &a, const QColor &b, qreal share)
{
    const auto blend = [share](int x, int y) { return int(std::lround(x * (1 - share) + y * share)); };
    return QColor(blend(a.red(), b.red()), blend(a.green(), b.green()), blend(a.blue(), b.blue()));
}

QColor shades::withAlpha(QColor color, qreal alpha)
{
    color.setAlphaF(float(alpha));
    return color;
}

qreal shades::lightness(const QColor &color)
{
    return (0.299 * color.red() + 0.587 * color.green() + 0.114 * color.blue()) / 255;
}

bool shades::isDark(const QColor &color)
{
    return lightness(color) <= 0.6;
}

QColor shades::textOn(const QColor &color)
{
    return isDark(color) ? QColor(Qt::white) : QColor(0, 0, 0, int(std::lround(BLACK * 255)));
}

QColor shades::cardOn(const QColor &ground)
{
    return mix(ground, Qt::white, isDark(ground) ? 0.1 : 0.6);
}

qreal shades::contrast(const QColor &a, const QColor &b)
{
    const auto luminance = [](const QColor &c) {
        const auto linear = [](qreal v) { return v <= 0.04045 ? v / 12.92 : std::pow((v + 0.055) / 1.055, 2.4); };
        return 0.2126 * linear(c.redF()) + 0.7152 * linear(c.greenF()) + 0.0722 * linear(c.blueF());
    };
    const qreal x = luminance(a), y = luminance(b);
    return (std::max(x, y) + 0.05) / (std::min(x, y) + 0.05);
}

QColor shades::readable(const QColor &color, const QColor &on)
{
    // On some grounds of a middling lightness not even white reads.
    std::array<QColor, 2> ends{Qt::white, Qt::black};
    if (!isDark(on))
        std::swap(ends[0], ends[1]);
    for (const QColor &end : ends)
        for (int step = 0; step <= 10; ++step)
            if (const QColor mixed = mix(color, end, step / 10.0); contrast(mixed, on) >= TEXT)
                return mixed;
    return ends[0];
}

QColor shades::solid(const QColor &accent)
{
    return readable(accent, Qt::white);
}

QColor shades::faint(const QColor &ink, const QColor &on)
{
    const qreal alpha = ink.alphaF() * TIME;
    return contrast(mix(on, ink, alpha), on) >= TEXT ? withAlpha(ink, alpha) : ink;
}

shades::Ticks shades::ticks(const QColor &accent, const QColor &on)
{
    const bool dark = isDark(on);
    const QColor white(Qt::white), ink = dark ? white : QColor(Qt::black);
    const qreal most = dark ? 1 : BLACK;
    QColor arrived = mix(on, ink, most);
    for (int share = 30; share < 100; ++share)
        if (const QColor mixed = mix(on, ink, share / 100.0 * most); contrast(mixed, on) >= SIGN) {
            arrived = mixed;
            break;
        }
    // More than half white it is no accent any more, and all of it is the easier
    // to tell from the others.
    const bool washed = dark && contrast(white, on) >= TEXT && contrast(mix(accent, white, 0.5), on) < TEXT;
    return {arrived, washed ? white : readable(accent, on)};
}
