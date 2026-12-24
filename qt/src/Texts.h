// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#pragma once
#include <QObject>
#include <QString>

// Interface texts: English in the source, Spanish from the generated table.
QString text(const QString &english);
QString textWith(const QString &english, const QString &argument);
// Text that comes from the daemon, translated when it is a known one.
QString daemonText(const QString &english);

// `T` in QML.
class Texts : public QObject
{
    Q_OBJECT
public:
    using QObject::QObject;
    Q_INVOKABLE QString of(const QString &english) const { return text(english); }
    Q_INVOKABLE QString fill(const QString &english, const QString &argument) const { return textWith(english, argument); }
};
