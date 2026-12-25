// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#pragma once
#include "ChatList.h"

#include <QByteArray>
#include <QJsonObject>
#include <QList>
#include <QString>

// What waits to be sent in a chat, as a file keeps it.
struct Kept {
    ChatKey chat = {};
    QString text = {};
    // The message that it answers, and one that was being changed with the text
    // it had by then. Empty without one.
    QJsonObject reply = {}, edit = {};
    QString edited = {};
    // A voice message that was recorded: its `media`, as it would be sent.
    QJsonObject recording = {};

    bool operator==(const Kept &) const = default;
    bool isEmpty() const { return text.trimmed().isEmpty() && reply.isEmpty() && edit.isEmpty() && recording.isEmpty(); }
    // What the list of chats shows of it. A change to a message that was sent
    // is no message to be.
    QString line() const;
};

// The file with what waits in every chat: neither another chat nor the end of
// the program loses it.
class DraftFile
{
public:
    explicit DraftFile(const QString &path) : path_(path) {}

    // Those of an earlier run. A file that cannot be read has none, and an
    // entry that cannot be read costs no other: of one with a message this
    // version does not know, its text is left.
    QList<Kept> read();
    // Takes the place of what the file has. The one before stays whole until
    // this one is, and without any there is no file.
    void write(QList<Kept> all);

private:
    QString path_;
    QByteArray written_;
};
