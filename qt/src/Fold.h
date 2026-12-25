// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#pragma once
#include <QJsonObject>
#include <QString>

// How the search over the chat list compares: capitals and accents do not
// count.
namespace search {

// A text as it is compared: in lower case and without accents.
QString fold(const QString &text);
// What a search is about, once it is written as `fold` does.
QString wanted(const QString &query);

// Where a chat was found. The better one is greater.
enum class Hit {
    None,
    // In what was said last.
    Said,
    Named,
};
// Whether a search for `wanted` finds a chat, by its name or by the line that
// is under it.
Hit hit(const QJsonObject &chat, const QString &wanted);

} // namespace search
