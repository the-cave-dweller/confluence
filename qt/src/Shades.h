// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#pragma once
#include <QColor>

// What follows from a colour: what can be written on it, and how others are
// made from it. The other interface works them out the same way.
namespace shades {

// `a` with this share of `b`, both solid.
QColor mix(const QColor &a, const QColor &b, qreal share);
QColor withAlpha(QColor color, qreal alpha);
// Perceived lightness, 0 to 1.
qreal lightness(const QColor &color);
// Whether white is written on it.
bool isDark(const QColor &color);
// The colour of a text on it.
QColor textOn(const QColor &color);
// A card on a background of the user's own: a shade of it that stands out.
QColor cardOn(const QColor &ground);

// The contrast of two solid colours, 1 to 21, as the guidelines for readable
// text measure it.
qreal contrast(const QColor &a, const QColor &b);
// `color`, as little changed as possible, so that it reads as text on `on`:
// taken towards white on a dark ground, towards black on a light one.
QColor readable(const QColor &color, const QColor &on);
// The bubble that has all of an accent. White is what is written on it, so where
// that would not read it is the accent that gives way.
QColor solid(const QColor &accent);
// The colour of the time of a message, which is a little fainter than its text,
// `ink`, unless it would not read then.
QColor faint(const QColor &ink, const QColor &on);

// The signs for how far a message got: of one that only arrived, and of one that
// was read. Both have the same shape, so the first is as faint as it can be, and
// the other reads as a text does.
struct Ticks {
    QColor arrived, read;
};
Ticks ticks(const QColor &accent, const QColor &on);

} // namespace shades
