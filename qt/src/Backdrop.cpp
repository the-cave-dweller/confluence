// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#include "Backdrop.h"

#include "Log.h"

#include <QPainter>
#include <QPainterPath>
#include <array>

namespace {

// How the drawings lie in their tile, and how large each one is there.
constexpr int COLUMNS = 5, ROWS = 4;
constexpr qreal SIZE = 0.8;
// How thick their lines are.
constexpr qreal STROKE = 1.5;

// In the order of their places. They are those of the other interface.
constexpr std::array<const char *, COLUMNS * ROWS> DRAWINGS{
    // A bubble.
    "M -9 -11 L 9 -11 C 13 -11 15 -9 15 -5 L 15 3 C 15 7 13 9 9 9 L -3 9 L -9 14 L -9 9 C -13 9 -15 7 -15 3 L -15 -5 C -15 -9 -13 -11 -9 -11 Z O -6 -1 1 O 0 -1 1 O 6 -1 1",
    // A paper plane.
    "M -15 -1 L 15 -13 L 7 14 L -1 5 Z M -1 5 L 15 -13 M -1 5 L -3 13 L 3 9",
    // A heart.
    "M 0 12 C -20 -1 -13 -13 -6 -13 C -3 -13 -1 -11 0 -8 C 1 -11 3 -13 6 -13 C 13 -13 20 -1 0 12 Z",
    // Notes.
    "O -7 10 4 M -3 10 L -3 -10 L 11 -13 L 11 7 O 7 7 4 M -3 -5 L 11 -8",
    // A sticker.
    "M -9 -13 L 9 -13 C 12 -13 13 -12 13 -9 L 13 3 L 3 13 L -9 13 C -12 13 -13 12 -13 9 L -13 -9 C -13 -12 -12 -13 -9 -13 Z M 13 3 L 7 3 C 4 3 3 4 3 7 L 3 13 O -5 -4 1 O 4 -4 1 M -7 3 C -5 6 -2 6 0 4",
    // A camera.
    "M -14 -7 L -7 -7 L -4 -11 L 4 -11 L 7 -7 L 14 -7 L 14 11 L -14 11 Z O 0 2 6",
    // A star.
    "M 0 -14 L 3.5 -4.9 L 13.3 -4.3 L 5.7 1.9 L 8.2 11.3 L 0 6 L -8.2 11.3 L -5.7 1.9 L -13.3 -4.3 L -3.5 -4.9 Z",
    // A microphone.
    "M -5 -9 C -5 -16 5 -16 5 -9 L 5 0 C 5 7 -5 7 -5 0 Z M -10 -1 C -10 13 10 13 10 -1 M 0 9.5 L 0 15 M -5 15 L 5 15",
    // A cup.
    "M -12 -6 L 8 -6 L 6 9 C 6 12 4 13 2 13 L -6 13 C -8 13 -10 12 -10 9 Z M 8 -3 C 15 -4 15 6 7 5 M -6 -15 C -9 -12 -3 -12 -6 -9 M 1 -15 C -2 -12 4 -12 1 -9",
    // An envelope.
    "M -15 -10 L 15 -10 L 15 10 L -15 10 Z M -15 -10 L 0 3 L 15 -10",
    // A smile.
    "O 0 0 14 O -5 -4 1.2 O 5 -4 1.2 M -7 4 C -4 9 4 9 7 4",
    // A leaf.
    "M -12 12 C -14 -6 -2 -14 13 -13 C 14 2 6 14 -8 8 M -12 12 L 5 -5",
    // A clock.
    "O 0 0 14 M 0 -8 L 0 0 L 6 4",
    // A present.
    "M -13 -5 L 13 -5 L 13 0 L -13 0 Z M -11 0 L -11 13 L 11 13 L 11 0 M 0 -5 L 0 13 M 0 -5 C -12 -6 -8 -16 0 -5 C 8 -16 12 -6 0 -5",
    // The moon.
    "M 6 -13 C -8 -14 -16 2 -8 10 C 0 16 12 12 13 3 C 4 7 -5 -3 6 -13 Z",
    // A telephone.
    "M -12 -9 C -12 -12 -9 -14 -7 -13 L -3 -6 L -6 -2 C -4 3 -1 6 4 8 L 8 4 L 14 8 C 15 11 12 14 9 14 C -3 13 -12 3 -12 -9 Z",
    // A cloud.
    "M -9 9 C -16 9 -16 -2 -9 -2 C -9 -12 5 -13 7 -4 C 15 -5 16 9 8 9 Z",
    // A lock.
    "M -10 -2 L 10 -2 L 10 13 L -10 13 Z M -6 -2 L -6 -7 C -6 -15 6 -15 6 -7 L 6 -2 O 0 5 2",
    // The sun.
    "O 0 0 6 M 0 -14 L 0 -10 M 0 10 L 0 14 M -14 0 L -10 0 M 10 0 L 14 0 M -10 -10 L -7 -7 M 7 7 L 10 10 M -10 10 L -7 7 M 7 -7 L 10 -10",
    // A paper clip.
    "M 10 -4 L -1 9 C -6 14 -13 8 -8 2 L 4 -11 C 8 -15 14 -10 10 -5 L 0 6 C -2 9 -6 6 -4 3 L 5 -7",
};

// The way of a pen that follows a drawing.
QPainterPath trace(const QString &drawing)
{
    QPainterPath path;
    const QStringList words = drawing.split(QLatin1Char(' '), Qt::SkipEmptyParts);
    qsizetype at = 0;
    const auto number = [&] { return at < words.size() ? words[at++].toDouble() : 0; };
    const auto point = [&] {
        const qreal x = number();
        return QPointF(x, number());
    };
    while (at < words.size()) {
        const QString word = words[at++];
        if (word == QLatin1String("M")) {
            path.moveTo(point());
        } else if (word == QLatin1String("L")) {
            path.lineTo(point());
        } else if (word == QLatin1String("C")) {
            const QPointF one = point(), other = point();
            path.cubicTo(one, other, point());
        } else if (word == QLatin1String("Z")) {
            path.closeSubpath();
        } else if (word == QLatin1String("O")) {
            const QPointF middle = point();
            const qreal radius = number();
            path.addEllipse(middle, radius, radius);
        } else {
            qCWarning(LOG) << "[ui] a drawing has a line of no kind:" << word;
        }
    }
    return path;
}

} // namespace

QString backdrop::named(const QString &name)
{
    return name == QLatin1String("none") || name == QLatin1String("doodles") ? name : QStringLiteral("dots");
}

int backdrop::side(const QString &name)
{
    return named(name) == QLatin1String("doodles") ? DOODLES : DOTS;
}

QStringList backdrop::drawings()
{
    return {DRAWINGS.begin(), DRAWINGS.end()};
}

QImage backdrop::tile(const QString &name, bool onDark, int pixels)
{
    const QString which = named(name);
    const qreal whole = side(which);
    QImage image(pixels, pixels, QImage::Format_ARGB32_Premultiplied);
    image.fill(Qt::transparent);
    if (which == QLatin1String("none"))
        return image;
    QPainter painter(&image);
    painter.setRenderHint(QPainter::Antialiasing);
    painter.scale(pixels / whole, pixels / whole);
    QColor ink(onDark ? Qt::white : Qt::black);
    if (which == QLatin1String("dots")) {
        ink.setAlphaF(0.06f);
        painter.setPen(Qt::NoPen);
        painter.setBrush(ink);
        painter.drawEllipse(QPointF(whole / 2, whole / 2), 1.2, 1.2);
        return image;
    }
    ink.setAlphaF(0.05f);
    painter.setPen(QPen(ink, STROKE / SIZE, Qt::SolidLine, Qt::RoundCap, Qt::RoundJoin));
    const qreal wide = whole / COLUMNS, high = whole / ROWS;
    constexpr std::array<qreal, 3> down{5, -6, 2};
    constexpr std::array<qreal, 7> turn{-0.22, 0.12, 0.3, -0.1, 0.2, -0.3, 0.05};
    for (size_t n = 0; n < DRAWINGS.size(); ++n) {
        const int column = int(n) % COLUMNS, row = int(n) / COLUMNS;
        // Every second row begins half a place further on, and nothing stands
        // quite straight nor quite in line.
        const qreal x = (column + (row % 2 == 0 ? 0.25 : 0.75)) * wide;
        const qreal y = (row + 0.5) * high + down[n % down.size()];
        const QPainterPath path = trace(QLatin1String(DRAWINGS[n]));
        // What goes over an edge comes in at the other one.
        for (const qreal from : {-whole, 0.0, whole}) {
            painter.save();
            painter.translate(x + from, y);
            painter.rotate(qRadiansToDegrees(turn[n % turn.size()]));
            painter.scale(SIZE, SIZE);
            painter.drawPath(path);
            painter.restore();
        }
    }
    return image;
}

QString backdrop::address(const QString &name, bool onDark)
{
    return QStringLiteral("image://pattern/%1/%2").arg(name, onDark ? QLatin1String("dark") : QLatin1String("light"));
}

PatternProvider::PatternProvider()
    : QQuickImageProvider(QQuickImageProvider::Image)
{
}

QImage PatternProvider::requestImage(const QString &id, QSize *size, const QSize &requested)
{
    const QString name = id.section(QLatin1Char('/'), 0, 0);
    const QImage image = backdrop::tile(name, id.section(QLatin1Char('/'), 1, 1) == QLatin1String("dark"), std::max(requested.width(), backdrop::side(name)));
    *size = image.size();
    return image;
}
