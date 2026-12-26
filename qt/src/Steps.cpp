// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#include "Steps.h"

#include <QObject>
#include <algorithm>

namespace {

// Lengths of the codes that always have the same one.
constexpr int TELEGRAM_CODE = 5;
constexpr int BEEPER_CODE = 6;

// The number in "the last 4 digits".
std::optional<int> lastDigits(const QString &prompt)
{
    const QString before = QStringLiteral("the last "), after = QStringLiteral(" digits");
    const qsizetype from = prompt.indexOf(before), to = from < 0 ? -1 : prompt.indexOf(after, from + before.size());
    if (to < 0)
        return std::nullopt;
    bool ok = false;
    const int digits = prompt.mid(from + before.size(), to - from - before.size()).toInt(&ok);
    return ok && digits > 0 ? std::optional(digits) : std::nullopt;
}

} // namespace

namespace steps {

std::optional<Route> routeOf(const QJsonObject &start, bool android)
{
    const QString kind = start["kind"].toString();
    if (kind == QLatin1String("whatsapp_qr"))
        return Route::WhatsappQr;
    if (kind == QLatin1String("whatsapp_code"))
        return android ? Route::WhatsappAndroid : Route::WhatsappNumber;
    if (kind == QLatin1String("telegram_qr"))
        return Route::TelegramQr;
    if (kind == QLatin1String("telegram"))
        return Route::TelegramNumber;
    if (kind == QLatin1String("beeper"))
        return Route::Beeper;
    if (kind == QLatin1String("matrix_sso"))
        return Route::MatrixBrowser;
    if (kind == QLatin1String("matrix_password"))
        return Route::MatrixPassword;
    return std::nullopt;
}

QStringList of(Route route)
{
    switch (route) {
    case Route::WhatsappQr:
        return {QT_TR_NOOP("Open WhatsApp on your phone"), QT_TR_NOOP("Tap Linked devices, then Link a device"), QT_TR_NOOP("Point your phone at this code")};
    case Route::WhatsappNumber:
        return {QT_TR_NOOP("Open WhatsApp on your phone"), QT_TR_NOOP("Tap Linked devices, Link a device, and Link with phone number"), QT_TR_NOOP("Type this code")};
    case Route::WhatsappAndroid:
        return {QT_TR_NOOP("Open WhatsApp for Android"), QT_TR_NOOP("Paste the code where WhatsApp asks for it"), QT_TR_NOOP("Wait here until it is linked")};
    case Route::TelegramQr:
        return {QT_TR_NOOP("Open Telegram on your phone"), QT_TR_NOOP("Tap Settings, Devices, then Link desktop device"), QT_TR_NOOP("Point your phone at this code")};
    case Route::TelegramNumber:
        return {QT_TR_NOOP("Type your number with its country code"), QT_TR_NOOP("Type the code Telegram sends you"), QT_TR_NOOP("If you use two-step verification, type your password")};
    case Route::Beeper:
        return {QT_TR_NOOP("Type the e-mail of your Beeper account"), QT_TR_NOOP("Type the code Beeper sends to it"), QT_TR_NOOP("Type your recovery key to read old messages")};
    case Route::MatrixBrowser:
        return {QT_TR_NOOP("Choose your server"), QT_TR_NOOP("Sign in with the browser"), QT_TR_NOOP("Come back here")};
    case Route::MatrixPassword:
        return {QT_TR_NOOP("Choose your server"), QT_TR_NOOP("Type your user name and password")};
    }
    return {};
}

std::optional<int> at(Route route, const QJsonObject &step)
{
    const bool asks = step["step"].toString() == QLatin1String("need_input");
    const QString prompt = step["prompt"].toString();
    switch (route) {
    // Something that is asked for comes after all of that, as the password of
    // Telegram does.
    case Route::WhatsappQr:
    case Route::WhatsappNumber:
    case Route::WhatsappAndroid:
    case Route::TelegramQr:
        return asks ? std::optional(int(of(route).size())) : std::nullopt;
    case Route::TelegramNumber:
        return asks && isSecret(prompt) ? 2 : 1;
    case Route::Beeper:
        return 1;
    case Route::MatrixBrowser:
        return asks && prompt.contains(QLatin1String("server")) ? 0 : 1;
    case Route::MatrixPassword:
        // Both are filled in before it begins.
        return !asks ? 2 : prompt.contains(QLatin1String("server")) ? 0 : 1;
    }
    return std::nullopt;
}

bool isSecret(const QString &prompt)
{
    return prompt.contains(QLatin1String("password"));
}

Field field(const QString &prompt)
{
    if (isSecret(prompt))
        return {Field::Password};
    for (const char *what : {"the word", "the phrase", "the address"})
        if (prompt.contains(QLatin1String(what)))
            return {Field::Words};
    // After a mistake the user sends it: what came may be longer than thought.
    if (!prompt.startsWith(QLatin1String("Enter ")))
        return {Field::Code};
    if (prompt.contains(QLatin1String("Telegram sent to your other devices")))
        return {Field::Code, TELEGRAM_CODE};
    if (prompt.contains(QLatin1String("Beeper sent to your e-mail")))
        return {Field::Code, BEEPER_CODE};
    return {Field::Code, lastDigits(prompt)};
}

QString answer(const Field &field, const QString &typed)
{
    if (field.kind == Field::Password)
        return typed;
    if (field.kind == Field::Words)
        return typed.trimmed();
    // As it is often written, in groups.
    QString code = typed;
    code.removeIf([](QChar c) { return c.isSpace() || c == u'-'; });
    return code;
}

bool goesByItself(const Field &field, const QString &typed)
{
    const QString code = answer(field, typed);
    return field.kind == Field::Code && field.length == code.size() && std::all_of(code.begin(), code.end(), [](QChar c) { return c >= u'0' && c <= u'9'; });
}

QStringList groups(const QString &code)
{
    QString all = code;
    all.removeIf([](QChar c) { return !c.isLetterOrNumber(); });
    const int size = all.size() % 4 == 0 ? 4 : 3;
    QStringList out;
    for (qsizetype i = 0; i < all.size(); i += size)
        out.append(all.mid(i, size));
    return out;
}

qint64 left(qint64 end, qint64 now)
{
    return end <= now ? 0 : (end - now + 999) / 1000;
}

QString countdown(qint64 seconds)
{
    return seconds > 0 ? QStringLiteral("%1:%2").arg(seconds / 60).arg(seconds % 60, 2, 10, QLatin1Char('0')) : QString();
}

} // namespace steps
