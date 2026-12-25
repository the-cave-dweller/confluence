// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#pragma once
#include "Cameras.h"

#include <QJsonValue>
#include <QList>
#include <QString>
#include <optional>

// The values to choose from in the settings, each with its words, and what is
// asked before one that deletes files.
namespace choices {

struct Way {
    QJsonValue value;
    QString title;
    bool operator==(const Way &) const = default;
};

// Those of a row by its name; none for one that is a switch. The one that is
// set is always among them, in its place.
QList<Way> of(const QString &row, const QJsonValue &now);

// The cameras a video call can start with. The one that is set and is not there
// keeps its place: it may only be unplugged. `there` is nothing until they were
// looked for.
QList<Way> cameras(const std::optional<QList<Camera>> &there, const QJsonValue &now);

QString daysName(int days);
QString ceilingName(int megabytes);
// The largest file that is downloaded by itself.
QString sizeName(int megabytes);
// What a kind of files that leaves by its age is called.
QString agedName(const QString &row);

struct Question {
    QString title, text;
    bool operator==(const Question &) const = default;
};
// What a change needs asked first, if anything: the daemon deletes as soon as
// it is told, and some networks do not give an old file again.
Question question(const QString &row, const QJsonValue &now, const QJsonValue &chosen);

} // namespace choices
