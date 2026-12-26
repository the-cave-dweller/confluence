// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#pragma once
#include <QObject>
#include <QString>
#include <optional>

// Interface texts: English in the source, Spanish from the generated table.
QString text(const QString &english);
QString textWith(const QString &english, const QString &argument);
// The same with two places to fill in, in the order they come. A value that
// holds a `{}` itself stays as it is.
QString textWith2(const QString &english, const QString &first, const QString &second);
// A text that counts something, with the count filled in: `one` is the
// wording for exactly one, `many` the one for any other number.
QString textCount(const QString &one, const QString &many, qsizetype count);
// Text that comes from the daemon or from a network, as far as the table
// knows it: also with a name or a number where an entry has its `{}`, with
// the cause of an error after it, or several sentences in a row. What someone
// wrote inside such a text (a name, a title, a caption) is never translated.
QString daemonText(const QString &english);
// The part of an error of the daemon or of a network that the user can be told,
// in their language: all of it, its beginning, or a cause it ends with. Nothing
// of what nobody knows.
std::optional<QString> knownText(const QString &error);
// What stands between the units and the decimals of a number.
QChar decimalMark();

// `T` in QML.
class Texts : public QObject
{
    Q_OBJECT
public:
    using QObject::QObject;
    Q_INVOKABLE QString of(const QString &english) const { return text(english); }
    Q_INVOKABLE QString fill(const QString &english, const QString &argument) const { return textWith(english, argument); }
    Q_INVOKABLE QString fill2(const QString &english, const QString &first, const QString &second) const { return textWith2(english, first, second); }
    Q_INVOKABLE QString count(const QString &one, const QString &many, int count) const { return textCount(one, many, count); }
};
