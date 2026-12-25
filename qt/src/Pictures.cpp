// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#include "Pictures.h"

#include <QFile>
#include <QImageReader>
#include <QPainter>
#include <QPainterPath>
#include <QSvgRenderer>
#include <algorithm>
#include <array>

namespace {

// `all` with a radius of its own for each corner: the two above and the two
// below, from left to right.
QPainterPath rounded(const QRectF &all, std::array<qreal, 4> corners)
{
    for (qreal &corner : corners)
        corner = std::clamp(corner, 0.0, std::min(all.width(), all.height()) / 2);
    const auto [topLeft, topRight, bottomLeft, bottomRight] = corners;
    QPainterPath path;
    path.moveTo(all.left() + topLeft, all.top());
    path.lineTo(all.right() - topRight, all.top());
    path.arcTo(all.right() - 2 * topRight, all.top(), 2 * topRight, 2 * topRight, 90, -90);
    path.lineTo(all.right(), all.bottom() - bottomRight);
    path.arcTo(all.right() - 2 * bottomRight, all.bottom() - 2 * bottomRight, 2 * bottomRight, 2 * bottomRight, 0, -90);
    path.lineTo(all.left() + bottomLeft, all.bottom());
    path.arcTo(all.left(), all.bottom() - 2 * bottomLeft, 2 * bottomLeft, 2 * bottomLeft, 270, -90);
    path.lineTo(all.left(), all.top() + topLeft);
    path.arcTo(all.left(), all.top(), 2 * topLeft, 2 * topLeft, 180, -90);
    path.closeSubpath();
    return path;
}

} // namespace

namespace pictures {

bool isAnimated(const QString &path)
{
    QFile file(path);
    if (!file.open(QIODevice::ReadOnly))
        return false;
    const QByteArray head = file.read(21);
    if (head.startsWith("GIF8"))
        return true;
    // An animated WebP declares it in the flags of its VP8X header.
    return head.size() == 21 && head.startsWith("RIFF") && head.mid(8, 8) == "WEBPVP8X" && (head[20] & 0x02);
}

QSize size(const QString &path)
{
    QImageReader reader(path);
    reader.setDecideFormatFromContent(true);
    const QSize size = reader.size();
    return reader.transformation() & QImageIOHandler::TransformationRotate90 ? size.transposed() : size;
}

QString address(const QString &path, int radius)
{
    if (path.isEmpty())
        return {};
    return QStringLiteral("image://picture/%1/%2").arg(radius).arg(QLatin1String(path.toUtf8().toHex()));
}

QString coverAddress(const QString &path, const QList<int> &corners)
{
    if (path.isEmpty())
        return {};
    QString shape = QStringLiteral("cover");
    for (int i = 0; i < 4; ++i)
        shape += QLatin1Char('-') + QString::number(corners.value(i));
    return QStringLiteral("image://picture/%1/%2").arg(shape, QLatin1String(path.toUtf8().toHex()));
}

} // namespace pictures

PictureProvider::PictureProvider()
    : QQuickImageProvider(QQuickImageProvider::Image, QQmlImageProviderBase::ForceAsynchronousImageLoading)
{
}

QImage PictureProvider::requestImage(const QString &id, QSize *size, const QSize &requested)
{
    const QString shape = id.section(QLatin1Char('/'), 0, 0);
    const bool cover = shape.startsWith(QLatin1String("cover-"));
    // A circle has none.
    const int radius = cover ? 0 : shape.toInt();
    std::array<qreal, 4> corners;
    corners.fill(radius);
    if (cover)
        for (size_t i = 0; i < corners.size(); ++i)
            corners[i] = shape.section(QLatin1Char('-'), int(i) + 1, int(i) + 1).toInt();
    QImageReader reader(QString::fromUtf8(QByteArray::fromHex(id.section(QLatin1Char('/'), 1).toLatin1())));
    reader.setDecideFormatFromContent(true);
    reader.setAutoTransform(true);
    const QSize whole = reader.size();
    const bool turned = reader.transformation() & QImageIOHandler::TransformationRotate90;
    const QSize box = turned ? requested.transposed() : requested;
    if (!whole.isEmpty() && !box.isEmpty()) {
        // A circle is filled; anything else fits in the box. Never enlarged.
        const QSize fit = whole.scaled(box, radius < 0 || cover ? Qt::KeepAspectRatioByExpanding : Qt::KeepAspectRatio);
        if (fit.width() < whole.width())
            reader.setScaledSize(fit.expandedTo({1, 1}));
    }
    QImage image = reader.read();
    if (image.isNull())
        return image;
    if (cover && !requested.isEmpty()) {
        if (const QSize fit = image.size().scaled(requested, Qt::KeepAspectRatioByExpanding); fit != image.size())
            image = image.scaled(fit, Qt::IgnoreAspectRatio, Qt::SmoothTransformation);
        image = image.copy((image.width() - requested.width()) / 2, (image.height() - requested.height()) / 2, requested.width(), requested.height());
    }
    if (radius < 0 || std::any_of(corners.begin(), corners.end(), [](qreal corner) { return corner > 0; })) {
        QRect part = image.rect();
        if (radius < 0) {
            const int side = std::min(part.width(), part.height());
            part = QRect((part.width() - side) / 2, (part.height() - side) / 2, side, side);
        }
        if (radius < 0)
            corners.fill(part.width() / 2.0);
        QImage shaped(part.size(), QImage::Format_ARGB32_Premultiplied);
        shaped.fill(Qt::transparent);
        QPainter painter(&shaped);
        painter.setRenderHint(QPainter::Antialiasing);
        painter.setPen(Qt::NoPen);
        QBrush brush(image);
        brush.setTransform(QTransform::fromTranslate(-part.x(), -part.y()));
        painter.setBrush(brush);
        painter.drawPath(rounded(QRectF({0, 0}, QSizeF(part.size())), corners));
        painter.end();
        image = shaped;
    }
    *size = image.size();
    return image;
}

IconProvider::IconProvider()
    : QQuickImageProvider(QQuickImageProvider::Image)
{
}

QImage IconProvider::requestImage(const QString &id, QSize *size, const QSize &requested)
{
    const QString name = id.section(QLatin1Char('/'), 0, 0), color = id.section(QLatin1Char('/'), 1, 1);
    QSvgRenderer renderer(QStringLiteral(":/icons/%1.svg").arg(name));
    QImage image(requested.isEmpty() ? QSize(24, 24) : requested, QImage::Format_ARGB32_Premultiplied);
    image.fill(Qt::transparent);
    QPainter painter(&image);
    renderer.render(&painter);
    if (!color.isEmpty()) {
        painter.setCompositionMode(QPainter::CompositionMode_SourceIn);
        painter.fillRect(image.rect(), QColor(QLatin1Char('#') + color));
    }
    painter.end();
    *size = image.size();
    return image;
}
