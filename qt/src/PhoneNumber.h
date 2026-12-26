// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#pragma once
#include <QObject>
#include <QString>

// Phone numbers as they are typed: with the code of their country, that can be
// recognised by it. `PhoneNumber` in QML.
class PhoneNumber : public QObject
{
    Q_OBJECT
public:
    using QObject::QObject;
    // The codes of the countries, each with the two letters of its flag.
    static const char *codes();
    // The country of the digits of a number, by the longest code they begin
    // with. Empty while it cannot be told.
    static QString country(const QString &digits);
    // The flag of the country of what was typed so far.
    static QString flag(const QString &typed);

    // What was typed as the networks want it: digits alone, without what is
    // dialled first to call abroad.
    Q_INVOKABLE static QString digits(const QString &typed);
    // Whether that can be a whole number.
    Q_INVOKABLE static bool isEnough(const QString &typed);
    // What stands before the field: the flag, and the sign that the user did
    // not type.
    Q_INVOKABLE static QString prefix(const QString &typed);
};
