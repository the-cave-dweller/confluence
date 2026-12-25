// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#include "Pictures.h"

#include <QFile>
#include <QImageReader>
#include <QPainter>
#include <QPainterPath>
#include <QSvgRenderer>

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

QString coverAddress(const QString &path, int radius, int corners)
{
    if (path.isEmpty())
        return {};
    return QStringLiteral("image://picture/cover-%1-%2/%3").arg(radius).arg(corners).arg(QLatin1String(path.toUtf8().toHex()));
}

} // namespace pictures

PictureProvider::PictureProvider()
    : QQuickImageProvider(QQuickImageProvider::Image, QQmlImageProviderBase::ForceAsynchronousImageLoading)
{
}

QImage PictureProvider::requestImage(const QString &id, QSize *size, const QSize &requested)
{
    QString shape = id.section(QLatin1Char('/'), 0, 0);
    const bool cover = shape.startsWith(QLatin1String("cover-"));
    int corners = album::Every;
    if (cover) {
        corners = shape.section(QLatin1Char('-'), 2).toInt();
        shape = shape.section(QLatin1Char('-'), 1, 1);
    }
    const int radius = shape.toInt();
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
    if (radius != 0) {
        QRect part = image.rect();
        if (radius < 0) {
            const int side = std::min(part.width(), part.height());
            part = QRect((part.width() - side) / 2, (part.height() - side) / 2, side, side);
        }
        QImage rounded(part.size(), QImage::Format_ARGB32_Premultiplied);
        rounded.fill(Qt::transparent);
        QPainter painter(&rounded);
        painter.setRenderHint(QPainter::Antialiasing);
        QPainterPath outline;
        const qreal r = radius < 0 ? part.width() / 2.0 : radius;
        const QRectF all({0, 0}, QSizeF(part.size()));
        outline.setFillRule(Qt::WindingFill);
        outline.addRoundedRect(all, r, r);
        // The others are filled up.
        const QSizeF square(std::min(r, all.width()), std::min(r, all.height()));
        if (!(corners & album::TopLeft))
            outline.addRect({all.topLeft(), square});
        if (!(corners & album::TopRight))
            outline.addRect({{all.width() - square.width(), 0}, square});
        if (!(corners & album::BottomLeft))
            outline.addRect({{0, all.height() - square.height()}, square});
        if (!(corners & album::BottomRight))
            outline.addRect({{all.width() - square.width(), all.height() - square.height()}, square});
        painter.setPen(Qt::NoPen);
        QBrush brush(image);
        brush.setTransform(QTransform::fromTranslate(-part.x(), -part.y()));
        painter.setBrush(brush);
        painter.drawPath(outline);
        painter.end();
        image = rounded;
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
