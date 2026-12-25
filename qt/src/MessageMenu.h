// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#pragma once
#include <QJsonObject>
#include <QList>
#include <QString>

// What can be done with one message. What is not possible with it is not in
// there.
namespace menu {

enum class Entry {
    Retry,
    // Send a voice message that did not leave as an audio file.
    AsAudio,
    Reply,
    Copy,
    Forward,
    Edit,
    SaveCopy,
    OpenWith,
    // Keep it as a sticker.
    Keep,
    DropFile,
    Details,
    Delete,
};

// What the daemon, the network and this device allow with a message.
struct Gates {
    // The daemon sends again, edits and deletes, forwards, and deletes single
    // files.
    bool resend = false, edit = false, forward = false, storage = false;
    // The network has its own text messages edited.
    bool edits = false;
    // The file of the message is here, and lies where the daemon keeps them.
    bool file = false, ours = false;
    // Stickers can be kept.
    bool keeps = false;
    // Something can be written in the chat.
    bool writes = false;
};

// The entries of a message, in their order. None for one that has no menu.
QList<Entry> entries(const QJsonObject &message, const Gates &may);
bool canReact(const QJsonObject &message);
bool canReply(const QJsonObject &message);
// Whether a message is deleted at once: nobody else has one that did not leave.
bool deletesAtOnce(const QJsonObject &message);

// The name of an entry in QML, what it says and its icon.
QString name(Entry entry);
QString label(Entry entry);
QString icon(Entry entry);

struct Line {
    QString name, value;
    bool operator==(const Line &) const = default;
};
// What `Details` says.
QList<Line> details(const QJsonObject &message);

} // namespace menu
