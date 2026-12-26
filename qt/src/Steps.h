// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#pragma once
#include <QJsonObject>
#include <QString>
#include <QStringList>
#include <optional>

// What linking an account takes, step by step, for each network and each way.
namespace steps {

// A network and a way to link an account of it.
enum class Route {
    WhatsappQr,
    WhatsappNumber,
    // With the WhatsApp for Android of this very device.
    WhatsappAndroid,
    TelegramQr,
    TelegramNumber,
    Beeper,
    MatrixBrowser,
    MatrixPassword,
};

// The way of a sign-in as the daemon is asked for it. The demo account has
// none: it is there at once.
std::optional<Route> routeOf(const QJsonObject &start, bool android);
// What the user does, in this order.
QStringList of(Route route);
// The one the user is at, from zero, by what the daemon is at. None where all
// of them are done elsewhere, and nothing here can tell how far that is.
std::optional<int> at(Route route, const QJsonObject &step);

// Whether what is asked for is typed hidden, and sent as it is.
bool isSecret(const QString &prompt);

// The field for an answer.
struct Field {
    enum Kind {
        Password,
        // A code of digits. One of a length that is known goes by itself.
        Code,
        // A word, a phrase or an address.
        Words,
    } kind;
    std::optional<int> length = {};
    bool operator==(const Field &) const = default;
};
// What a text that asks for something wants to have typed.
Field field(const QString &prompt);
// What is sent of what was typed. Empty when there is nothing to send.
QString answer(const Field &field, const QString &typed);
// Whether a code is complete, and need not wait for a button.
bool goesByItself(const Field &field, const QString &typed);

// A code in the groups it is read in.
QStringList groups(const QString &code);
// Seconds left until `end`, at `now`, both in milliseconds. One that has begun
// counts.
qint64 left(qint64 end, qint64 now);
// That as it is shown. Empty once there is nothing left.
QString countdown(qint64 seconds);

} // namespace steps
