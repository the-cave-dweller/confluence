// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#pragma once
#include <QJsonObject>
#include <QSize>
#include <QString>

// What an interface shows of a message's media, as far as it can be told
// without a screen.
namespace media {

enum class View {
    // Queued behind others, or waiting for the account or the next try.
    Waiting,
    Downloading,
    // The file is at hand.
    Here,
    // The server has it no more.
    Gone,
    Failed,
    // It can be asked for.
    NotHere,
};

struct State {
    View view = View::NotHere;
    // Of a download, in bytes; `total` is -1 when the server does not tell.
    qint64 done = 0, total = -1;
    // The file is on its way out, and not here.
    bool up = false;
    // Whether what is on its way can be stopped.
    bool stoppable = true;

    // Whether a tap stops a download instead of asking for one.
    bool coming() const { return view == View::Waiting || view == View::Downloading; }
    // How much has come; -1 when it is not known.
    int percent() const;
    // Its name in QML.
    QString name() const;
};

// What to show, from the transfer of the message (empty when there is none),
// what its content says and whether the file it names is there. One that is
// there can be seen, also while a better copy of it comes. A download under way
// says more than the message; an upload says nothing about the file.
State stateOf(const QJsonObject &transfer, const QJsonObject &content, bool exists);
// Whether the file of a message of the user's is on its way out: until it has
// left, a ring stands on it.
bool goesUp(const QJsonObject &message);
// How far the file of such a message is. `tells`: its account says how much has
// left; of any other, only that it is on its way.
State uploadOf(const QJsonObject &transfer, bool tells);

// 0:07
QString clock(qint64 ms);
// 18 kB, 1.2 MB; empty for a size nobody knows.
QString sizeText(qint64 bytes);
// The place a picture takes in a conversation. It keeps its proportions as
// long as they fit in between the limits, on a phone or on a wide window;
// beyond them it is cropped. An empty size is one nobody knows yet.
QSize box(const QSize &picture, bool wide);
// The icon for a kind of file, by its name in the resources.
QString fileIcon(const QString &mime);
// What kind of file it is in a few letters: its extension, or else what its
// type says.
QString typeName(const QString &name, const QString &mime);
// What stands under the button in the middle of a picture or a video.
QString note(const State &state, const QJsonObject &content);
// The line under the name of a file.
QString fileLine(const State &state, const QJsonObject &content);
// The line under a voice message or an audio file that is not loaded.
QString caption(const State &state, const QJsonObject &content);
// Whether a download that failed with `error` needs no word of its own: the
// user stopped it, or its message says it.
bool isSilent(const QString &error);

} // namespace media
