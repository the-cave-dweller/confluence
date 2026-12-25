// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#pragma once
#include <QList>
#include <QString>
#include <QStringList>

// The links in what somebody wrote.
namespace links {

// A piece of a text.
struct Range {
    qsizetype at = 0, length = 0;
    bool operator==(const Range &) const = default;
};

// Where the links of a text are, in their order: `http` and `https`, without
// what the sentence puts after them.
QList<Range> find(const QString &text);
// What they are, each once.
QStringList of(const QString &text);

} // namespace links
