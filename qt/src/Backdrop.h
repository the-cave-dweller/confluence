// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#pragma once
#include <QImage>
#include <QQuickImageProvider>
#include <QStringList>

// What is behind a conversation while there is no picture: dots, or small
// drawings of what one sends there. A pattern is one tile that is repeated, drawn
// once for a dark ground and once for a light one.
namespace backdrop {

// Side of the tiles.
constexpr int DOTS = 22, DOODLES = 240;

// The name of a pattern as the file of the look has it: `none`, `dots` or
// `doodles`. One that is not known is the usual one.
QString named(const QString &name);
// Side of the tile of a pattern.
int side(const QString &name);
// The drawings, each around the middle of its own place and at most 16 to each
// side. `M` goes to a point, `L` draws a line to one, `C` a curve, `Z` closes and
// `O` is a circle, with its middle and its radius.
QStringList drawings();
// The tile of a pattern with this many pixels to a side.
QImage tile(const QString &name, bool onDark, int pixels);
// Its address for an `Image`, whose `sourceSize` says how many those are.
QString address(const QString &name, bool onDark);

} // namespace backdrop

// image://pattern/NAME/GROUND, where the ground is `dark` or `light`.
class PatternProvider : public QQuickImageProvider
{
public:
    PatternProvider();
    QImage requestImage(const QString &id, QSize *size, const QSize &requested) override;
};
