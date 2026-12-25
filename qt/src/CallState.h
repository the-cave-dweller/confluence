// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#pragma once
#include <QJsonArray>
#include <QJsonObject>
#include <QString>
#include <optional>

// What follows from the state of a call as the daemon tells it.
namespace calls {

// What becomes of the screen of one that ended.
enum class End {
    // Somebody hung up, which is nothing to wonder about: it goes at once.
    Gone,
    // It says why for a moment.
    Passes,
    // It offers to call again, until the user is done with it.
    Stays,
};
End endOf(const QJsonObject &call);
// Why it ended, for the user.
QString endText(const QJsonObject &call);
// What the line under the name says at a time, in milliseconds since 1970.
QString stateText(const QJsonObject &call, qint64 now);

// How long a call may be about to begin before it can be placed again. Tests
// shorten it.
inline qint64 stuckMs = 8'000;
// Whether it can be placed once more instead of waited for: one between two
// that the user placed and that has been connecting for too long. `connecting`
// is for how many milliseconds; nothing when nobody saw it begin to.
bool mayCallAgain(const QJsonObject &call, std::optional<qint64> connecting);

bool isEnded(const QJsonObject &call);
// Whether a call is among those the daemon still has going.
bool isAmong(const QString &id, const QJsonArray &calls);

} // namespace calls
