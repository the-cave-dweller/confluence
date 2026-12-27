// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#pragma once
#include <QDate>
#include <QJsonObject>
#include <QString>
#include <optional>

// What a message of the daemon says, in the words of the interface.
namespace messages {

QString kindName(const QString &kind);
// What a message is to the interface: `text`, `deleted`, `unsupported`,
// `service`, or the kind of its media.
QString kindOf(const QJsonObject &message);
bool isMedia(const QJsonObject &message);
bool isText(const QJsonObject &message);
// What is written in its bubble.
QString bodyOf(const QJsonObject &message);
// What somebody wrote in it: its text, or the words under its media.
QString textOf(const QJsonObject &message);
QString senderOf(const QJsonObject &message);
// Stands for a message when it is quoted.
QString summary(const QJsonObject &message);
// Spaces and new lines of any kind are one space.
QString oneLine(const QString &text);

QDate dayOf(qint64 time);
// How a day is told of as of `today`: the nearer it is, the shorter. In the last
// week its name is enough, and in the same year there is no need to say which.
QString dayText(const QDate &day, const QDate &today = QDate::currentDate());
// 3 December 2026
QString dateText(const QDate &day);
// 09:41
QString clock(qint64 time);
// Today, 09:41
QString stamp(qint64 time);

// Whether the file of a message is here. The path it was once kept at says
// little: caches get emptied.
bool hasFile(const QJsonObject &message);
// Whether it has not reached the network: its id is one the daemon gave it.
bool isLocal(const QJsonObject &message);
bool isFailed(const QJsonObject &message);
bool isWaiting(const QJsonObject &message);
// Whether both say the same, as one that was sent and the one that came of it.
bool sayTheSame(const QJsonObject &one, const QJsonObject &other);
// Whether one more try is offered for one that was not sent. `resend`: the
// daemon can.
bool canRetry(const QJsonObject &message, bool resend);

// What a message that waits to be sent waits for.
struct Wait {
    enum What {
        Connection,
        // So many `seconds`, which are counted down.
        Seconds,
        // The time `at`.
        Until,
    };
    What what = Connection;
    qint64 seconds = 0, at = 0;
    bool operator==(const Wait &) const = default;
};
std::optional<Wait> waitOf(const QJsonObject &message, qint64 now);
// The line under it; empty when it waits for nothing.
QString waitText(const QJsonObject &message, qint64 now);

// What a quote shows of the message that is answered.
struct Quote {
    QString who, what;
    // The file of a small picture of it, if there is one.
    QString picture;
    // Whether a tap goes there: it is, or was, in this conversation.
    bool leads = true;
    bool operator==(const Quote &) const = default;
};
// Of the message that `message` answers: `quoted` when it is loaded, or else
// what `message` itself knows of it.
Quote quoteOf(const QJsonObject &message, const QJsonObject *quoted);

// Who is writing or recording a voice message. Somebody who records is not told
// of as writing too, and what is recorded goes first.
QString activityText(const QStringList &typing, const QStringList &recording, bool group);

} // namespace messages
