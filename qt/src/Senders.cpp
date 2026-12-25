// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#include "Senders.h"

#include "Messages.h"

#include <cstdlib>

namespace {

// Two bubbles with this much time between them do not belong together.
constexpr qint64 PAUSE = 5 * 60 * 1000;

// Whether a message is a line of its own, without a bubble.
bool isLine(const QJsonObject &message)
{
    return messages::kindOf(message) == QLatin1String("service");
}

} // namespace

bool senders::begins(Place place)
{
    return place == Place::Single || place == Place::First;
}

bool senders::ends(Place place)
{
    return place == Place::Single || place == Place::Last;
}

QString senders::name(Place place)
{
    switch (place) {
    case Place::Single:
        return QStringLiteral("single");
    case Place::First:
        return QStringLiteral("first");
    case Place::Middle:
        return QStringLiteral("middle");
    case Place::Last:
        break;
    }
    return QStringLiteral("last");
}

bool senders::goesOn(const QJsonObject &before, const QJsonObject &message)
{
    const bool mine = message["outgoing"].toBool();
    const qint64 then = before["ts"].toInteger(), now = message["ts"].toInteger();
    // What goes out may not say yet who sends it.
    return before["outgoing"].toBool() == mine && (mine || before["sender"] == message["sender"]) && !isLine(before) && !isLine(message)
        && std::llabs(now - then) < PAUSE && messages::dayOf(then) == messages::dayOf(now);
}

senders::Shows senders::shows(Place place, bool always, const QString &status, const QString &last)
{
    const bool time = always || ends(place);
    return {time, time || status != last || status == QLatin1String("failed")};
}

int senders::colorOf(const QString &sender)
{
    quint32 hash = 0x811c9dc5;
    const QByteArray bytes = sender.toUtf8();
    for (const char byte : bytes)
        hash = (hash ^ quint8(byte)) * 0x01000193;
    // The low bits alone hardly tell two addresses apart.
    return int((hash ^ hash >> 8 ^ hash >> 16 ^ hash >> 24) & 0xff) % COLORS;
}
