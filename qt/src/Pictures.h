// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#pragma once
#include "Album.h"

#include <QQuickImageProvider>
#include <QSize>

// Facts about picture files, read from their first bytes.
namespace pictures {

bool isAnimated(const QString &path);
// Size as shown, turned as its metadata says; empty when it is no picture.
QSize size(const QString &path);
// The address of a picture for an `Image`, with its corners rounded by
// `radius` units of a picture `Image.sourceSize` big; -1 makes a circle of
// its middle.
QString address(const QString &path, int radius);
// The same, filling `Image.sourceSize` whatever its shape: what does not fit is
// cropped, and a small one is enlarged. `corners`: those that are round, of
// `album::Corner`.
QString coverAddress(const QString &path, int radius, int corners = album::Every);

} // namespace pictures

// image://picture/RADIUS/PATH-IN-HEX, or cover-RADIUS-CORNERS: decodes to the size
// asked for, off the main thread, and rounds the corners there.
class PictureProvider : public QQuickImageProvider
{
public:
    PictureProvider();
    QImage requestImage(const QString &id, QSize *size, const QSize &requested) override;
};

// image://icon/NAME/RRGGBB: an icon of the program in one colour.
class IconProvider : public QQuickImageProvider
{
public:
    IconProvider();
    QImage requestImage(const QString &id, QSize *size, const QSize &requested) override;
};
