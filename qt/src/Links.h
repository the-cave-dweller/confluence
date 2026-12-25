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
// A text as `Text.StyledText` reads it, with its links to be tapped. Everything
// else shows as it was written. Empty when there is no link.
QString markup(const QString &text);

// The link that was opened last, and when, in milliseconds. Two taps in a row
// are one.
class Last
{
public:
    // Whether a link that is tapped at `now` is to be opened.
    bool opens(const QString &link, qint64 now);

private:
    QString link_;
    qint64 at_ = 0;
};

} // namespace links
