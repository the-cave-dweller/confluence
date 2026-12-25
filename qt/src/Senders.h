// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#pragma once
#include "Album.h"

#include <QJsonObject>
#include <QString>

// Who wrote what: which bubbles belong together because one person sent them one
// after the other, and the colour each person has.
namespace senders {

// The place of a bubble among those that belong together.
enum class Place { Single, First, Middle, Last };

// Whether none that belongs with it comes before it, and after it.
bool begins(Place place);
bool ends(Place place);
// `single`, `first`, `middle` or `last`.
QString name(Place place);
// Whether a bubble goes on with what the one right before it began: `before` is
// the last message of that one, and `message` the first of this one.
bool goesOn(const QJsonObject &before, const QJsonObject &message);

// The place of the bubble that shows `run`, in a list of `count` messages that
// has the newest first. `at` gives the message of a row. The bubble of the row
// `strip` has the line over it that says where the new ones begin, which parts it
// from the one before; -1 without one.
template<typename At>
Place placeOf(const album::Run &run, int count, const At &at, int strip = -1)
{
    const bool begun = run.last + 1 < count && run.last != strip && goesOn(at(run.last + 1), at(run.last));
    const bool more = run.first > 0 && run.first - 1 != strip && goesOn(at(run.first), at(run.first - 1));
    return begun ? more ? Place::Middle : Place::Last : more ? Place::First : Place::Single;
}
// The last of the bubbles that belong together with one.
template<typename At>
album::Run lastOf(album::Run run, int count, const At &at, int strip = -1)
{
    while (!ends(placeOf(run, count, at, strip)))
        run = album::around(run.first - 1, count, at);
    return run;
}

// Of the bubbles that belong together the last one shows the time for all of
// them, unless every one `always` does. The others say what became of them when
// it is something else than of the `last` one.
struct Shows {
    bool time, mark;
    bool operator==(const Shows &) const = default;
};
Shows shows(Place place, bool always, const QString &status, const QString &last);

// How many colours there are for names. `Theme` has them.
constexpr int COLORS = 8;
// The colour of the name of somebody, by their address: a name can change, and
// two people may have the same one. The other interface gives the same.
int colorOf(const QString &sender);

} // namespace senders
