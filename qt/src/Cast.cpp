// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#include "Cast.h"

#include <algorithm>
#include <numeric>

Cast::Cast(QObject *parent)
    : QObject(parent)
{
    wait_.setSingleShot(true);
    connect(&wait_, &QTimer::timeout, this, &Cast::cast);
}

QList<bool> Cast::choose(const QList<Actor> &actors)
{
    QList<int> order(actors.size());
    std::iota(order.begin(), order.end(), 0);
    std::stable_sort(order.begin(), order.end(), [&actors](int a, int b) {
        const Actor &one = actors[a], &other = actors[b];
        return one.opened != other.opened ? one.opened : one.middle > other.middle;
    });
    QList<bool> out(actors.size());
    int left = MOST;
    for (const int i : std::as_const(order)) {
        if (left == 0)
            break;
        if (!actors[i].wants || !actors[i].isSeen())
            continue;
        out[i] = true;
        --left;
    }
    return out;
}

void Cast::join(QQuickItem *picture)
{
    if (!picture || std::any_of(players_.cbegin(), players_.cend(), [picture](const Player &one) { return one.picture == picture; }))
        return;
    players_.append(Player{picture, {}});
    connect(picture, &QQuickItem::visibleChanged, this, &Cast::look);
    // Its place goes to another one.
    connect(picture, &QObject::destroyed, this, &Cast::look);
    look();
}

void Cast::leave(QQuickItem *picture)
{
    if (players_.removeIf([picture](const Player &one) { return one.picture == picture; }) == 0)
        return;
    picture->disconnect(this);
    look();
}

void Cast::look()
{
    if (!wait_.isActive())
        wait_.start(since_.isValid() ? int(std::max<qint64>(0, AGAIN_MS - since_.elapsed())) : 0);
}

// The list it is in, which says when it is scrolled and when something comes
// into it.
void Cast::find(Player &player)
{
    if (player.view)
        return;
    for (QQuickItem *at = player.picture->parentItem(); at; at = at->parentItem()) {
        if (!at->inherits("QQuickFlickable"))
            continue;
        player.view = at;
        for (const char *signal : {SIGNAL(contentYChanged()), SIGNAL(contentHeightChanged()), SIGNAL(heightChanged())})
            connect(at, signal, this, SLOT(look()), Qt::UniqueConnection);
        return;
    }
}

void Cast::cast()
{
    since_.start();
    players_.removeIf([](const Player &one) { return !one.picture; });
    QList<Actor> actors;
    for (Player &player : players_) {
        find(player);
        const QQuickItem *picture = player.picture;
        Actor actor;
        actor.opened = picture->property("opened").toBool();
        actor.wants = picture->isVisible() && picture->property("wants").toBool();
        const QPointF middle(picture->width() / 2, picture->height() / 2);
        actor.middle = picture->mapToItem(player.view, middle).y();
        if (player.view)
            actor.room = player.view->height();
        actors.append(actor);
    }
    const QList<bool> chosen = choose(actors);
    // First those that stop: there are never more than that.
    for (const bool plays : {false, true})
        for (int i = 0; i < chosen.size(); ++i)
            if (chosen[i] == plays && players_[i].picture)
                players_[i].picture->setProperty("chosen", plays);
}
