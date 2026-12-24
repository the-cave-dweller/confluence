// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#pragma once
#include <QByteArray>
#include <QList>

// A QR code of any bytes, correction level M. `dark` holds side × side
// modules, row by row; it is empty when the data does not fit.
struct QrCode {
    int side = 0;
    QList<bool> dark;
    static QrCode of(const QByteArray &data);
};
