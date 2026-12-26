// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#include "PhoneNumber.h"

#include "Tests.h"

#include <QSet>
#include <algorithm>

// Phone numbers as they are typed.
class NumberTest : public QObject
{
    Q_OBJECT

private Q_SLOTS:
    void aNumberIsOnlyItsDigits()
    {
        QCOMPARE(PhoneNumber::digits("+1 555 0142"), "15550142");
        QCOMPARE(PhoneNumber::digits("001 (555) 01-42"), "15550142");
        QCOMPARE(PhoneNumber::digits("phone"), "");
        QVERIFY(!PhoneNumber::isEnough("+1 555 01"));
        QVERIFY(PhoneNumber::isEnough("+1 555 014"));
        QVERIFY(!PhoneNumber::isEnough("0000000000"));
    }

    void aCountryIsToldByItsCode()
    {
        const QList<std::pair<const char *, const char *>> cases{
            {"34 612 345 678", "ES"},
            {"+5", ""},
            {"+52 55", "MX"},
            {"+1", "US"},
            {"+1 555 0142", "US"},
            // Those that share a code are told apart by what comes after it.
            {"+1 416", "CA"},
            {"+1 809", "DO"},
            {"+7 701", "KZ"},
            {"+7 916", "RU"},
            {"00 44", "GB"},
            {"", ""},
            {"+999", ""},
        };
        for (const auto &[typed, letters] : cases)
            QVERIFY2(PhoneNumber::country(PhoneNumber::digits(typed)) == letters, typed);
    }

    void theFlagStandsBeforeTheSign()
    {
        const QString spain = QStringLiteral(u"\U0001F1EA\U0001F1F8");
        QCOMPARE(PhoneNumber::flag("34"), spain);
        QCOMPARE(PhoneNumber::prefix(""), "+");
        QCOMPARE(PhoneNumber::prefix("34 6"), spain + " +");
        // Typed by the user it is there already.
        QCOMPARE(PhoneNumber::prefix("+34 6"), spain);
        QCOMPARE(PhoneNumber::prefix("+"), "");
    }

    void theCodesAreSound()
    {
        QSet<QString> seen;
        const QStringList entries = QString::fromLatin1(PhoneNumber::codes()).split('|');
        QVERIFY(entries.size() > 200);
        for (const QString &entry : entries) {
            const QStringList parts = entry.split(' ');
            QVERIFY2(parts.size() == 2, qPrintable(entry));
            const QString &code = parts[0], &letters = parts[1];
            QVERIFY2(!code.isEmpty() && std::all_of(code.begin(), code.end(), [](QChar c) { return c >= '0' && c <= '9'; }) && !code.startsWith('0'), qPrintable(entry));
            QVERIFY2(letters.size() == 2 && std::all_of(letters.begin(), letters.end(), [](QChar c) { return c >= 'A' && c <= 'Z'; }), qPrintable(entry));
            QVERIFY2(!seen.contains(code), qPrintable(code + " is there twice"));
            seen.insert(code);
        }
    }
};

CONFLUENCE_TEST(NumberTest, "number")
#include "number.moc"
