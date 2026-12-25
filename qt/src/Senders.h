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

// Whether none that belongs with it comes after it.
bool ends(Place place);
// `single`, `first`, `middle` or `last`.
QString name(Place place);
// Whether a bubble goes on with what the one right before it began: `before` is
// the last message of that one, and `message` the first of this one.
bool goesOn(const QJsonObject &before, const QJsonObject &message);

// The place of the bubble that shows `run`, in a list of `count` messages that
// has the newest first. `at` gives the message of a row.
template<typename At>
Place placeOf(const album::Run &run, int count, const At &at)
{
    const bool begun = run.last + 1 < count && goesOn(at(run.last + 1), at(run.last));
    const bool more = run.first > 0 && goesOn(at(run.first), at(run.first - 1));
    return begun ? more ? Place::Middle : Place::Last : more ? Place::First : Place::Single;
}

// How many colours there are for names. `Theme` has them.
constexpr int COLORS = 8;
// The colour of the name of somebody, by their address: a name can change, and
// two people may have the same one. The other interface gives the same.
int colorOf(const QString &sender);

} // namespace senders
