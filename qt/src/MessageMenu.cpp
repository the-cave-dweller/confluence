// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#include "MessageMenu.h"

#include "Media.h"
#include "Messages.h"
#include "OneFile.h"
#include "Texts.h"

#include <QDateTime>
#include <QLocale>
#include <utility>

namespace {

// Whether a message stays here until something else happens: it did not leave,
// and nothing of it is on its way.
bool isHeld(const QJsonObject &message)
{
    return messages::isLocal(message) && (message["status"].toString() == QLatin1String("failed") || messages::isWaiting(message));
}

// Whether a message can become a sticker. One in a format that cannot be drawn
// here cannot be kept either.
bool isKeepable(const QJsonObject &message)
{
    const QString kind = messages::kindOf(message), mime = message["content"]["mime"].toString();
    return kind == QLatin1String("image") || (kind == QLatin1String("sticker") && (mime.isEmpty() || mime.startsWith(QLatin1String("image/"))));
}

} // namespace

bool menu::canReact(const QJsonObject &message)
{
    const QString kind = messages::kindOf(message);
    return !messages::isLocal(message) && kind != QLatin1String("deleted") && kind != QLatin1String("service");
}

// The same ones: those the network has, and that say something.
bool menu::canReply(const QJsonObject &message)
{
    return canReact(message);
}

QList<menu::Entry> menu::entries(const QJsonObject &message, const Gates &may)
{
    const QString kind = messages::kindOf(message);
    if (kind == QLatin1String("deleted") || kind == QLatin1String("service"))
        return {};
    const bool local = messages::isLocal(message), media = messages::isMedia(message), text = messages::isText(message);
    const bool retry = messages::canRetry(message, may.resend);
    // What its sender or its chat protects is only to be looked at.
    const bool free = !message["protected"].toBool();
    const bool leaves = onefile::mayLeave(message);
    const bool file = may.file && leaves;
    const std::pair<Entry, bool> all[] = {
        {Entry::Retry, retry},
        {Entry::AsAudio, retry && kind == QLatin1String("voice")},
        {Entry::Reply, may.writes && canReply(message)},
        {Entry::Copy, free && !messages::textOf(message).isEmpty()},
        {Entry::Forward, may.forward && !local && !message["no_forward"].toBool() && (leaves || (free && text))},
        {Entry::Edit, may.writes && may.edit && may.edits && message["outgoing"].toBool() && !local && text},
        {Entry::SaveCopy, file},
        {Entry::OpenWith, file},
        {Entry::Keep, may.keeps && !local && leaves && isKeepable(message)},
        {Entry::DropFile, may.storage && media && may.file && may.ours && !local},
        {Entry::Details, true},
        {Entry::Delete, may.edit && (!local || isHeld(message))},
    };
    QList<Entry> out;
    for (const auto &[entry, there] : all)
        if (there)
            out.append(entry);
    return out;
}

bool menu::deletesAtOnce(const QJsonObject &message)
{
    return isHeld(message);
}

QString menu::name(Entry entry)
{
    switch (entry) {
    case Entry::Retry:
        return QStringLiteral("retry");
    case Entry::AsAudio:
        return QStringLiteral("as-audio");
    case Entry::Reply:
        return QStringLiteral("reply");
    case Entry::Copy:
        return QStringLiteral("copy");
    case Entry::Forward:
        return QStringLiteral("forward");
    case Entry::Edit:
        return QStringLiteral("edit");
    case Entry::SaveCopy:
        return QStringLiteral("save");
    case Entry::OpenWith:
        return QStringLiteral("open-with");
    case Entry::Keep:
        return QStringLiteral("keep");
    case Entry::DropFile:
        return QStringLiteral("drop");
    case Entry::Details:
        return QStringLiteral("details");
    case Entry::Delete:
        return QStringLiteral("delete");
    }
    return {};
}

QString menu::label(Entry entry)
{
    switch (entry) {
    case Entry::Retry:
        return text("Try again");
    case Entry::AsAudio:
        return text("Send as an audio file");
    case Entry::Reply:
        return text("Reply");
    case Entry::Copy:
        return text("Copy");
    case Entry::Forward:
        return text("Forward");
    case Entry::Edit:
        return text("Edit");
    case Entry::SaveCopy:
        return text("Save a copy…");
    case Entry::OpenWith:
        return text("Open with another application");
    case Entry::Keep:
        return text("Save to stickers");
    case Entry::DropFile:
        return text("Delete from this device");
    case Entry::Details:
        return text("Details");
    case Entry::Delete:
        return text("Delete");
    }
    return {};
}

QString menu::icon(Entry entry)
{
    switch (entry) {
    case Entry::Retry:
        return QStringLiteral("retry");
    case Entry::AsAudio:
        return QStringLiteral("music");
    case Entry::Reply:
        return QStringLiteral("reply");
    case Entry::Copy:
        return QStringLiteral("copy");
    case Entry::Forward:
        return QStringLiteral("forward");
    case Entry::Edit:
        return QStringLiteral("edit");
    case Entry::SaveCopy:
        return QStringLiteral("download");
    case Entry::OpenWith:
        return QStringLiteral("export");
    case Entry::Keep:
        return QStringLiteral("star");
    case Entry::DropFile:
        return QStringLiteral("broom");
    case Entry::Details:
        return QStringLiteral("info");
    case Entry::Delete:
        return QStringLiteral("trash");
    }
    return {};
}

QList<menu::Line> menu::details(const QJsonObject &message)
{
    const QString status = message["status"].toString();
    QString state;
    if (!message["outgoing"].toBool())
        state = text("Received");
    else if (status == QLatin1String("failed") || (status == QLatin1String("pending") && messages::isWaiting(message)))
        state = text("Not sent");
    else if (status == QLatin1String("pending"))
        state = text("Sending");
    else if (status == QLatin1String("delivered"))
        state = text("Delivered");
    else if (status == QLatin1String("read"))
        state = text("Read");
    else
        state = text("Sent");
    const QDateTime when = QDateTime::fromMSecsSinceEpoch(message["ts"].toInteger());
    QList<Line> out{{state, messages::dateText(when.date()) + QStringLiteral(", ") + when.toString(QStringLiteral("HH:mm:ss"))}};
    if (messages::isMedia(message)) {
        const QJsonObject content = message["content"].toObject();
        if (const QString name = content["file_name"].toString(); !name.isEmpty())
            out.append({text("File"), name});
        if (const QString size = media::sizeText(content["size"].toInteger()); !size.isEmpty())
            out.append({text("Size"), size});
    }
    return out;
}
