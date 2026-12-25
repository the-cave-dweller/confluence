// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#include "Previews.h"

#include "Links.h"
#include "Messages.h"

#include <utility>

QString Previews::linkOf(const QJsonObject &message)
{
    if (!messages::isText(message))
        return {};
    const QString text = messages::bodyOf(message);
    const QList<links::Range> found = links::find(text);
    return found.isEmpty() ? QString() : text.sliced(found.first().at, found.first().length);
}

bool Previews::saysSomething(const Card &card)
{
    return !card.title.trimmed().isEmpty() || !card.description.trimmed().isEmpty() || !card.picture.isEmpty();
}

bool Previews::want(bool wanted)
{
    return std::exchange(wanted_, wanted) != wanted;
}

QStringList Previews::ask(const QList<QJsonObject> &seen)
{
    QStringList out;
    if (!wanted_)
        return out;
    for (const QJsonObject &message : seen) {
        const QString link = linkOf(message);
        if (link.isEmpty() || asked_.contains(link))
            continue;
        asked_.insert(link, {});
        out.append(link);
    }
    return out;
}

bool Previews::came(const QString &link, const Card &card)
{
    const bool shows = saysSomething(card);
    if (shows)
        asked_.insert(link, card);
    return shows;
}

const Card *Previews::known(const QJsonObject &message) const
{
    const auto at = asked_.constFind(linkOf(message));
    return at != asked_.cend() && saysSomething(*at) ? &*at : nullptr;
}
