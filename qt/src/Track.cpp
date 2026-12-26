// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#include "Track.h"

#include "Texts.h"

#include <QFileInfo>
#include <algorithm>
#include <cstdlib>

std::optional<Track> Track::of(const QJsonObject &message)
{
    const QJsonObject content = message["content"].toObject();
    const QString kind = content["kind"].toString();
    const bool voice = kind == QLatin1String("voice");
    if (content["type"].toString() != QLatin1String("media") || (!voice && kind != QLatin1String("audio")))
        return {};
    const bool outgoing = message["outgoing"].toBool();
    return Track{
        .chat = {message["account"].toString(), message["chat"].toString()},
        .message = message["id"].toString(),
        .path = content["path"].toString(),
        .who = outgoing ? text("You") : message["sender_name"].toString(),
        .file = content["file_name"].toString(),
        .length = content["duration_ms"].toInteger(),
        .time = message["ts"].toInteger(),
        .voice = voice,
        .outgoing = outgoing,
        .unheard = !outgoing && !message["played"].toBool(),
        .gone = content["state"].toString() == QLatin1String("gone"),
    };
}

Track Track::take(const QString &path, qint64 length)
{
    Track out;
    out.path = path;
    out.length = length;
    out.outgoing = true;
    return out;
}

bool Track::here() const
{
    return !path.isEmpty() && QFileInfo(path).isFile();
}

QString Track::label() const
{
    if (voice)
        return text("Voice message");
    return file.isEmpty() ? text("Audio") : file;
}

void Track::refresh(const QJsonObject &now)
{
    if (now["id"].toString() != message && now["replaces"].toString() != message)
        return;
    // One that was deleted meanwhile plays to its end.
    if (const auto track = of(now)) {
        const bool still = unheard;
        *this = *track;
        // Whether it was listened to is decided when it starts.
        unheard &= still;
    }
}

void Track::renamed(const ChatKey &old, const ChatKey &now)
{
    if (chat == old)
        chat = now;
}

Queue::Queue(const QList<QJsonObject> &messages)
{
    const auto first = messages.isEmpty() ? std::nullopt : Track::of(messages.first());
    if (!first || !first->voice)
        return;
    for (qsizetype i = 1; i < messages.size() && tracks_.size() < LIMIT; ++i)
        if (const auto track = Track::of(messages[i]); track && track->voice)
            tracks_.append(*track);
}

void Queue::take(const QJsonObject &message, const Track &current)
{
    const QString id = message["id"].toString(), replaced = message["replaces"].toString();
    const auto track = Track::of(message);
    if (!track || !track->voice) {
        forget(id);
        return;
    }
    const auto known = std::find_if(tracks_.begin(), tracks_.end(), [&](const Track &t) { return t.message == id || t.message == replaced; });
    if (known != tracks_.end()) {
        *known = *track;
    } else if (track->time > current.time && id != current.message && tracks_.size() < LIMIT) {
        const auto after = std::find_if(tracks_.begin(), tracks_.end(), [&track](const Track &t) { return t.time > track->time; });
        tracks_.insert(after, *track);
    }
}

void Queue::forget(const QString &message)
{
    tracks_.removeIf([&message](const Track &t) { return t.message == message; });
}

void Queue::renamed(const ChatKey &old, const ChatKey &now)
{
    for (Track &track : tracks_)
        track.renamed(old, now);
}

std::optional<Track> Queue::next()
{
    while (!tracks_.isEmpty())
        if (const Track track = tracks_.takeFirst(); !track.gone || track.here())
            return track;
    return {};
}

bool Queue::empty() const
{
    return std::all_of(tracks_.begin(), tracks_.end(), [](const Track &t) { return t.gone && !t.here(); });
}

static constexpr int SPEEDS[] = {100, 150, 200};

int speed::next(int speed)
{
    const auto at = std::find(std::begin(SPEEDS), std::end(SPEEDS), speed);
    return at == std::end(SPEEDS) || at + 1 == std::end(SPEEDS) ? SPEEDS[0] : at[1];
}

int speed::nearest(int speed)
{
    return *std::min_element(std::begin(SPEEDS), std::end(SPEEDS), [speed](int a, int b) { return std::abs(a - speed) < std::abs(b - speed); });
}

QString speed::label(int speed, QChar mark)
{
    QString out = QString::number(speed / 100);
    if (speed % 100)
        out += mark + QString::number(speed % 100 / 10);
    return out + QStringLiteral("×");
}
