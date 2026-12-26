// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#pragma once
#include "ChatList.h"

#include <QJsonObject>
#include <QList>
#include <QString>
#include <optional>

// Something to listen to: the voice message or the audio file of a message.
struct Track {
    ChatKey chat;
    QString message;
    // Where its file is, or was.
    QString path;
    // Who sent it.
    QString who;
    QString file;
    qint64 length = 0, time = 0;
    // A voice message, and not an audio file.
    bool voice = true;
    bool outgoing = false;
    // It came in and was not listened to yet.
    bool unheard = false;
    // The server has it no more.
    bool gone = false;

    // The track a message is, if it is one.
    static std::optional<Track> of(const QJsonObject &message);
    // A recording that was not sent yet, to be heard before that. It is of no
    // message, and nothing is played after it.
    static Track take(const QString &path, qint64 length);
    bool isTake() const { return message.isEmpty(); }
    // One text for the account, the chat and the message.
    QString name() const { return QStringList{chat.first, chat.second, message}.join(QLatin1Char('\n')); }
    bool here() const;
    // What it is called where the sender is named beside it.
    QString label() const;
    // Takes over what the message says by now, when it is this one, also with
    // the name it got when it was sent.
    void refresh(const QJsonObject &now);
    void renamed(const ChatKey &old, const ChatKey &now);
};

// The voice messages to play after the one that plays, the next one first.
class Queue
{
public:
    static constexpr qsizetype LIMIT = 50;

    Queue() = default;
    // Those that come after the first of `messages`, which are in their order.
    // Other kinds of message are left out, and an audio file is followed by
    // nothing.
    explicit Queue(const QList<QJsonObject> &messages);

    // Takes in a message reported while `current` plays: one that waits here
    // changed, or a new one came after it.
    void take(const QJsonObject &message, const Track &current);
    void forget(const QString &message);
    void renamed(const ChatKey &old, const ChatKey &now);
    // Before all others.
    void putFirst(const Track &track) { tracks_.prepend(track); }
    // Takes the next one out. One that nobody has any more is passed over.
    std::optional<Track> next();
    // Whether nothing in it can be played.
    bool empty() const;
    const QList<Track> &tracks() const { return tracks_; }

private:
    QList<Track> tracks_;
};

// How fast it plays, in percent.
namespace speed {

int next(int speed);
// The one on offer that is closest to one asked for from outside.
int nearest(int speed);
// As its button says it: 1×, 1.5×, 2×.
QString label(int speed, QChar mark);

} // namespace speed
