// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#include "Drafts.h"

#include "Log.h"
#include "Messages.h"
#include "Paths.h"
#include "Texts.h"

#include <QFile>
#include <QFileInfo>
#include <QJsonArray>
#include <QJsonDocument>
#include <algorithm>
#include <cstdio>

namespace {

// A message is one when it says where it is.
QJsonObject messageIn(const QJsonValue &value)
{
    const QJsonObject message = value.toObject();
    return message["id"].isString() && message["ts"].isDouble() && message["content"].isObject() ? message : QJsonObject();
}

QJsonObject stored(const Kept &kept)
{
    QJsonObject out{{"account", kept.chat.first}, {"chat", kept.chat.second}, {"text", kept.text}};
    if (!kept.reply.isEmpty())
        out["reply"] = kept.reply;
    if (!kept.edit.isEmpty())
        out["edit"] = QJsonObject{{"message", kept.edit}, {"text", kept.edited}};
    if (!kept.recording.isEmpty())
        out["recording"] = kept.recording;
    return out;
}

Kept entryOf(const QJsonObject &entry)
{
    Kept out;
    out.chat = {entry["account"].toString(), entry["chat"].toString()};
    out.text = entry["text"].toString();
    out.reply = messageIn(entry["reply"]);
    out.edit = messageIn(entry["edit"]["message"]);
    if (const QString changed = entry["edit"]["text"].toString(); !out.edit.isEmpty())
        out.edited = changed;
    else if (!changed.isEmpty())
        out.text = out.text.trimmed().isEmpty() ? changed : changed + QLatin1Char('\n') + out.text;
    // The files of the service can be cleared at any time.
    if (const QJsonObject recording = entry["recording"].toObject(); QFileInfo(recording["path"].toString()).isFile())
        out.recording = recording;
    return out;
}

} // namespace

QString Kept::line() const
{
    const QString words = messages::oneLine(text).trimmed();
    return words.isEmpty() && !recording.isEmpty() ? ::text("Voice message") : words;
}

QList<Kept> DraftFile::read()
{
    QFile file(path_);
    if (!file.exists())
        return {};
    if (!file.open(QIODevice::ReadOnly)) {
        qCWarning(LOG) << "[drafts] cannot read what was left unsent:" << file.errorString();
        return {};
    }
    written_ = file.readAll();
    const QJsonDocument document = QJsonDocument::fromJson(written_);
    if (!document.isArray())
        qCWarning(LOG) << "[drafts] the file with what was left unsent is not readable";
    QList<Kept> out;
    const QJsonArray entries = document.array();
    for (const QJsonValue &entry : entries)
        if (const Kept kept = entryOf(entry.toObject()); !kept.chat.first.isEmpty() && !kept.chat.second.isEmpty() && !kept.isEmpty())
            out.append(kept);
    return out;
}

void DraftFile::write(QList<Kept> all)
{
    all.removeIf([](const Kept &kept) { return kept.isEmpty(); });
    std::sort(all.begin(), all.end(), [](const Kept &a, const Kept &b) { return a.chat < b.chat; });
    QJsonArray entries;
    for (const Kept &kept : std::as_const(all))
        entries.append(stored(kept));
    const QByteArray text = entries.isEmpty() ? QByteArray() : QJsonDocument(entries).toJson(QJsonDocument::Compact);
    if (text == written_)
        return;
    if (text.isEmpty()) {
        if (!QFile::remove(path_) && QFile::exists(path_)) {
            qCWarning(LOG) << "[drafts] cannot take the file away";
            return;
        }
        written_.clear();
        return;
    }
    paths::makePrivate(QFileInfo(path_).path());
    QFile file(path_ + QStringLiteral(".new"));
    file.remove();
    // Made so, and nobody else can read it from its first letter on.
    const bool whole = file.open(QIODevice::WriteOnly | QIODevice::NewOnly, QFile::ReadOwner | QFile::WriteOwner) && file.write(text) == text.size() && file.flush();
    file.close();
    // In one step: `QFile::rename` does not write over another file.
    if (whole && std::rename(QFile::encodeName(file.fileName()).constData(), QFile::encodeName(path_).constData()) == 0)
        written_ = text;
    else
        qCWarning(LOG) << "[drafts] cannot keep what was left unsent:" << file.errorString();
}
