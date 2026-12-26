// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#pragma once
#include <QString>
#include <functional>

// What the user is told of something that failed: what did not happen, and why
// when that is known. The whole of the error goes to the log.

// `error` is the text of the daemon or of the link, in English. `action` is the
// sentence for what was not done, as in "Could not start the call".
QString explain(const QString &error, const QString &action);
// Only why, as it stands alone: for a page that says by itself what was not
// done. Empty when nobody knows it. This one leaves the log to who asks.
QString why(const QString &error);
// Whether one more try can end in another way: once there is a connection again.
// Not where the daemon or the network said why it does not do it, and what
// nobody knows may say just that.
bool mayPass(const QString &error);
// What the daemon or a network says as it stands alone: much of it goes on
// after something else and begins with a small letter.
QString alone(const QString &text);
// A sentence as it goes on after a colon. A name keeps its capital.
QString goingOn(const QString &sentence);

// Asks for the same once more.
using Again = std::function<void()>;
