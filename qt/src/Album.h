// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#pragma once
#include <QJsonObject>
#include <QList>
#include <QStringList>

// Pictures or files that were sent together and share one bubble: which
// messages those are, what the bubble says of all of them at once, and where
// each picture goes in it.
namespace album {

// Room between two pictures.
constexpr int GAP = 2;

// Whether a message goes on with the album of the one right before it. The line
// that says that a day begins stands between two of them.
bool goesOn(const QJsonObject &before, const QJsonObject &message);

// The rows that share a bubble in a list that has the newest message first.
// The one of the oldest, `last`, has it.
struct Run {
    int first = 0, last = 0;
    int size() const { return last - first + 1; }
    bool operator==(const Run &) const = default;
};
// Those of the message at `row`, out of `count`. `at` gives the message of a
// row.
template<typename At>
Run around(int row, int count, const At &at)
{
    Run run{row, row};
    while (run.last + 1 < count && goesOn(at(run.last + 1), at(run.last)))
        ++run.last;
    while (run.first > 0 && goesOn(at(run.first), at(run.first - 1)))
        --run.first;
    return run;
}

// An album as the one message that its bubble tells of, from its parts in their
// order: the first of them, with the first caption, the time of the last one and
// what became of all of them.
QJsonObject together(const QList<QJsonObject> &parts);
// Where the captions of an album go: those of its files each under its own, when
// there are several, and beneath all of it the one there is, or the first of its
// pictures.
struct Captions {
    // One for each file, empty where it has none of its own.
    QStringList own;
    QString all;
    bool operator==(const Captions &) const = default;
};
Captions captions(const QList<QJsonObject> &pictures, const QList<QJsonObject> &files);
// The part that a tap on one of the reactions of an album is about: the one the
// user gave it to, or else one that has it. Empty without one.
QJsonObject reacted(const QList<QJsonObject> &parts, const QString &emoji);
// How far they got: as far as the one that got least.
QString worst(const QList<QJsonObject> &parts);

enum Corner { TopLeft = 1, TopRight = 2, BottomLeft = 4, BottomRight = 8, Every = 15 };

// The place of a picture.
struct Cell {
    int x = 0, y = 0, w = 0, h = 0;
    // How many pictures come after this one and have no place.
    int more = 0;
    bool operator==(const Cell &) const = default;
};
// The places of `n` pictures in a bubble with room for `width`, which they fill.
// Beyond `own` they get wider, but not higher.
QList<Cell> layout(int n, int width, int own);
// How high all of that is.
int height(const QList<Cell> &cells);
// Which of its corners are corners of the whole, too: those are round.
int corners(const Cell &cell, int width, int height);

} // namespace album
