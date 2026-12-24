// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#pragma once
#include <QObject>
#include <QString>

// Interface texts: English in the source, Spanish from the generated table.
QString text(const QString &english);
QString textWith(const QString &english, const QString &argument);
// A text that counts something, with the count filled in: `one` is the
// wording for exactly one, `many` the one for any other number.
QString textCount(const QString &one, const QString &many, qsizetype count);
// Text that comes from the daemon or from a network, as far as the table
// knows it: also with a name or a number where an entry has its `{}`, with
// the cause of an error after it, or several sentences in a row. What someone
// wrote inside such a text (a name, a title, a caption) is never translated.
QString daemonText(const QString &english);

// `T` in QML.
class Texts : public QObject
{
    Q_OBJECT
public:
    using QObject::QObject;
    Q_INVOKABLE QString of(const QString &english) const { return text(english); }
    Q_INVOKABLE QString fill(const QString &english, const QString &argument) const { return textWith(english, argument); }
    Q_INVOKABLE QString count(const QString &one, const QString &many, int count) const { return textCount(one, many, count); }
};
