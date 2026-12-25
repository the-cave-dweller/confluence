// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#pragma once
#include <QColor>
#include <QJsonObject>
#include <QStringList>

// The ready-made themes. Each has a set of colours for a light interface and
// one for a dark one, and its name is kept beside the colours that were on show
// when it was chosen, for whoever does not know the name. A `look` is what the
// file of the look says, and `system` the accent that is in use while none is
// chosen.
namespace presets {

// Whether a key of the file is one of the colours a theme sets.
bool isColor(const QString &key);
// In the order they are shown. The first is no theme but the colours of the
// system.
QStringList names();
// The accent it has; none if that is the user's, or the system's.
QColor accent(const QString &name);

// Whether two looks have the same theme, by its name, and the same colours.
bool isSame(const QJsonObject &a, const QJsonObject &b);
// The name as the colours beside it tell. Whoever does not know of it changes
// only them, and files from before have no name. One that is not known here
// stays, and so do its colours.
QJsonObject settled(QJsonObject look, const QColor &system);
// With the colours of its theme as it is in a light or a dark interface.
QJsonObject worn(QJsonObject look, bool dark, const QColor &system);
// The same choices in a theme.
QJsonObject dressed(QJsonObject look, const QString &name, bool dark, const QColor &system);
// The same choices with one colour changed. That is no theme any more, and has
// the other colours of the one it was.
QJsonObject recolored(const QJsonObject &look, bool dark, const QColor &system, const QString &key, const QJsonValue &color);

} // namespace presets
