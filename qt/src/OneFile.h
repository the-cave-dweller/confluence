// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#pragma once
#include <QJsonObject>
#include <QString>

// What can be done with the file of one message besides showing it.
namespace onefile {

// Whether a file lies in a folder, once every link is followed.
bool liesIn(const QString &folder, const QString &file);
// Whether a file lies where the daemon keeps the ones of messages. Any other is
// the user's own, who sent it from there.
bool isOurs(const QString &path);
// Whether the file of a message may be kept elsewhere, opened with another
// program or sent on. What its sender or its chat protects, and what is to be
// looked at once, stays in here.
bool mayLeave(const QJsonObject &message);
// The name a copy of the file is given at first: its own, or else one for what
// it is and when it was sent.
QString copyName(const QJsonObject &message);
// Copies a file over whatever is there. The copy belongs to the user like any
// other file, not to this program alone. Returns whether all of it is there.
bool copy(const QString &from, const QString &to);

} // namespace onefile
