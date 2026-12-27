// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#include "Messages.h"

#include "Media.h"
#include "Texts.h"

#include <QDateTime>
#include <QFileInfo>
#include <QLocale>
#include <algorithm>

namespace {

// `form` with the parts of a day in it. It has their order, and the words between
// them.
QString written(const QDate &day, QString form)
{
    return form.replace(QLatin1String("%-d"), QString::number(day.day())).replace(QLatin1String("%B"), QLocale().monthName(day.month()))
        .replace(QLatin1String("%Y"), QString::number(day.year()));
}

// Some languages write the days of the week in small letters, and these stand on
// their own.
QString capital(const QString &text)
{
    return QLocale().toUpper(text.left(1)) + text.mid(1);
}

} // namespace

QString messages::kindName(const QString &kind)
{
    if (kind == QLatin1String("image"))
        return text("Photo");
    if (kind == QLatin1String("video"))
        return text("Video");
    if (kind == QLatin1String("audio"))
        return text("Audio");
    if (kind == QLatin1String("voice"))
        return text("Voice message");
    if (kind == QLatin1String("sticker"))
        return text("Sticker");
    return text("File");
}

QString messages::kindOf(const QJsonObject &message)
{
    const QJsonObject content = message["content"].toObject();
    const QString type = content["type"].toString();
    if (type == QLatin1String("media"))
        return content["kind"].toString();
    if (type == QLatin1String("notice") || type == QLatin1String("call"))
        return QStringLiteral("service");
    return type;
}

bool messages::isMedia(const QJsonObject &message)
{
    return message["content"]["type"].toString() == QLatin1String("media");
}

bool messages::isText(const QJsonObject &message)
{
    return message["content"]["type"].toString() == QLatin1String("text");
}

QString messages::bodyOf(const QJsonObject &message)
{
    const QJsonObject content = message["content"].toObject();
    const QString type = content["type"].toString();
    if (type == QLatin1String("media"))
        return content["caption"].toString();
    if (type == QLatin1String("deleted"))
        return text("Message deleted");
    if (type == QLatin1String("unsupported"))
        return daemonText(content["description"].toString());
    if (type == QLatin1String("call")) {
        const bool video = content["video"].toBool();
        if (content["missed"].toBool())
            return video ? text("Missed video call") : text("Missed call");
        const QString name = video ? text("Video call") : text("Voice call");
        return content["duration_ms"].isDouble() ? name + QStringLiteral(" · ") + media::clock(content["duration_ms"].toInteger()) : name;
    }
    return content["body"].toString();
}

QString messages::textOf(const QJsonObject &message)
{
    return isText(message) || isMedia(message) ? bodyOf(message) : QString();
}

QString messages::senderOf(const QJsonObject &message)
{
    return message["outgoing"].toBool() ? text("You") : message["sender_name"].toString();
}

QString messages::summary(const QJsonObject &message)
{
    const QJsonObject content = message["content"].toObject();
    if (isMedia(message) && content["caption"].toString().isEmpty())
        return kindName(content["kind"].toString());
    return bodyOf(message).section(QLatin1Char('\n'), 0, 0).left(160);
}

QString messages::oneLine(const QString &text)
{
    return text.simplified();
}

QDate messages::dayOf(qint64 time)
{
    return QDateTime::fromMSecsSinceEpoch(time).date();
}

QString messages::dayText(const QDate &day, const QDate &today)
{
    const qint64 ago = day.daysTo(today);
    if (ago == 0)
        return text("Today");
    if (ago == 1)
        return text("Yesterday");
    if (ago > 1 && ago < 7)
        return capital(QLocale().dayName(day.dayOfWeek()));
    return capital(day.year() == today.year() ? written(day, text("%-d %B")) : dateText(day));
}

QString messages::dateText(const QDate &day)
{
    return written(day, text("%-d %B %Y"));
}

QString messages::clock(qint64 time)
{
    return QDateTime::fromMSecsSinceEpoch(time).toString(QStringLiteral("HH:mm"));
}

QString messages::stamp(qint64 time)
{
    return dayText(dayOf(time)) + QStringLiteral(", ") + clock(time);
}

bool messages::hasFile(const QJsonObject &message)
{
    const QString path = message["content"]["path"].toString();
    return !path.isEmpty() && QFileInfo(path).isFile();
}

bool messages::isLocal(const QJsonObject &message)
{
    return message["id"].toString().startsWith(QLatin1String("local-"));
}

bool messages::isFailed(const QJsonObject &message)
{
    return message["outgoing"].toBool() && message["status"].toString() == QLatin1String("failed");
}

bool messages::isWaiting(const QJsonObject &message)
{
    return message["send"]["phase"].toString() == QLatin1String("waiting");
}

bool messages::sayTheSame(const QJsonObject &one, const QJsonObject &other)
{
    // Its file may have another name by now.
    return (isText(one) || isMedia(one)) && kindOf(one) == kindOf(other) && textOf(one).trimmed() == textOf(other).trimmed();
}

bool messages::canRetry(const QJsonObject &message, bool resend)
{
    // One that is on the network under an id of its own cannot be sent again.
    return resend && isFailed(message) && isLocal(message) && (!message["send"].isObject() || message["send"]["retry"].toBool());
}

std::optional<messages::Wait> messages::waitOf(const QJsonObject &message, qint64 now)
{
    if (!isWaiting(message))
        return {};
    const QJsonObject send = message["send"].toObject();
    const QString code = send["code"].toString();
    if (code == QLatin1String("offline") || !send["at"].isDouble())
        return Wait{Wait::Connection};
    const qint64 at = send["at"].toInteger();
    if (code == QLatin1String("rate") || code == QLatin1String("slow_mode"))
        // The second that has begun is still to wait for.
        return Wait{Wait::Seconds, (std::max<qint64>(0, at - now) + 999) / 1000};
    return Wait{Wait::Until, 0, at};
}

QString messages::waitText(const QJsonObject &message, qint64 now)
{
    const std::optional<Wait> wait = waitOf(message, now);
    if (!wait)
        return {};
    switch (wait->what) {
    case Wait::Seconds:
        return textWith("Sends in {}", media::clock(wait->seconds * 1000));
    case Wait::Until:
        return textWith("Sends at {}", clock(wait->at));
    case Wait::Connection:
        break;
    }
    return text("Waiting for connection");
}

messages::Quote messages::quoteOf(const QJsonObject &message, const QJsonObject *quoted)
{
    const auto there = [](const QString &file) { return !file.isEmpty() && QFileInfo(file).isFile(); };
    const QJsonObject reply = message["reply"].toObject();
    // Only a part of it may have been quoted.
    const QString part = reply["quote"].toString();
    if (quoted) {
        const QJsonObject content = (*quoted)["content"].toObject();
        const QString kind = kindOf(*quoted), path = content["path"].toString();
        QString picture = content["thumbnail"].toString();
        if (!there(picture))
            picture = (kind == QLatin1String("image") || kind == QLatin1String("sticker")) && there(path) ? path : QString();
        return {senderOf(*quoted), oneLine(part.isEmpty() ? summary(*quoted) : part), picture, true};
    }
    if (!message["reply"].isObject())
        return {{}, text("Message not loaded"), {}, true};
    QString what;
    if (reply["gone"].toBool())
        what = text("Message deleted");
    else if (!part.isEmpty())
        what = part;
    else if (!reply["text"].toString().isEmpty())
        what = reply["text"].toString();
    else
        what = reply["kind"].toString().isEmpty() ? text("Message not loaded") : kindName(reply["kind"].toString());
    const QString picture = reply["thumbnail"].toString();
    return {reply["sender_name"].toString(), oneLine(what), there(picture) ? picture : QString(),
        !reply["gone"].toBool() && reply["chat"].toString().isEmpty()};
}

QString messages::activityText(const QStringList &typing, const QStringList &recording, bool group)
{
    if (recording.size() == 1)
        return textWith("{} is recording a voice message…", recording.first());
    if (!recording.isEmpty())
        return textWith("{} are recording voice messages…", recording.join(QStringLiteral(", ")));
    if (typing.isEmpty())
        return {};
    return group && typing.size() == 1 ? textWith("{} is typing…", typing.first()) : text("typing…");
}
