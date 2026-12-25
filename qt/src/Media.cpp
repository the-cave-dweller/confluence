// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#include "Media.h"

#include "Texts.h"

#include <QStringList>
#include <algorithm>
#include <cmath>

namespace {

struct Box {
    // Least and largest width, and the largest height.
    double least, most, tall;
};
constexpr Box NARROW{240, 300, 340}, WIDE{240, 320, 400};
// A button with a line of text under it has to go in.
constexpr double LEAST_HEIGHT = 96;
constexpr QSize UNKNOWN{240, 180};

QString percentText(const media::State &state)
{
    const int percent = state.percent();
    return percent < 0 ? QString() : QStringLiteral("%1 %").arg(percent);
}

bool isShort(const QString &extension)
{
    return !extension.isEmpty() && extension.size() <= 6 && std::all_of(extension.begin(), extension.end(), [](QChar c) { return c.unicode() < 128 && c.isLetterOrNumber(); });
}

} // namespace

int media::State::percent() const
{
    // A server can say less than what comes.
    return view != View::Downloading || total <= 0 ? -1 : int(double(std::clamp<qint64>(done, 0, total)) * 100 / double(total));
}

QString media::State::name() const
{
    switch (view) {
    case View::Waiting:
        return QStringLiteral("waiting");
    case View::Downloading:
        return QStringLiteral("downloading");
    case View::Here:
        return QStringLiteral("here");
    case View::Gone:
        return QStringLiteral("gone");
    case View::Failed:
        return QStringLiteral("failed");
    case View::NotHere:
        break;
    }
    return QStringLiteral("remote");
}

media::State media::stateOf(const QJsonObject &transfer, const QJsonObject &content, bool exists)
{
    if (exists && !content["path"].toString().isEmpty())
        return {View::Here};
    if (!transfer["upload"].toBool()) {
        const QString state = transfer["state"].toString();
        if (state == QLatin1String("waiting"))
            return {View::Waiting};
        if (state == QLatin1String("running"))
            return {View::Downloading, transfer["done"].toInteger(), transfer["total"].toInteger(-1)};
    }
    const QString rest = content["state"].toString();
    if (rest == QLatin1String("gone"))
        return {View::Gone};
    if (rest == QLatin1String("failed"))
        return {View::Failed};
    // One the user stopped looks like one never asked for.
    return {View::NotHere};
}

bool media::goesUp(const QJsonObject &message)
{
    const QJsonObject content = message["content"].toObject();
    // A sticker is small, and shown at once.
    if (!message["outgoing"].toBool() || message["status"].toString() != QLatin1String("pending")
        || content["type"].toString() != QLatin1String("media") || content["kind"].toString() == QLatin1String("sticker"))
        return false;
    const QString phase = message["send"]["phase"].toString();
    return phase.isEmpty() || phase == QLatin1String("queued") || phase == QLatin1String("uploading") || phase == QLatin1String("sending");
}

media::State media::uploadOf(const QJsonObject &transfer, bool tells)
{
    const qint64 done = transfer["done"].toInteger(), total = transfer["total"].toInteger(-1);
    // With all of it gone it is too late to stop it.
    const bool runs = tells && transfer["upload"].toBool() && transfer["state"].toString() == QLatin1String("running") && total > 0 && done < total;
    return runs ? State{View::Downloading, done, total, true, true} : State{View::Waiting, 0, -1, true, false};
}

QString media::clock(qint64 ms)
{
    return QStringLiteral("%1:%2").arg(ms / 60000).arg(ms / 1000 % 60, 2, 10, QLatin1Char('0'));
}

QString media::sizeText(qint64 bytes)
{
    if (bytes <= 0)
        return {};
    if (bytes < 1000)
        return QStringLiteral("%1 B").arg(bytes);
    if (bytes < 999'500)
        return QStringLiteral("%1 kB").arg(std::llround(double(bytes) / 1000));
    // One that would read as 1000 is one of the next unit.
    double value = double(bytes) / 1'000'000;
    const char *unit = "MB";
    for (const char *next : {"GB", "TB"}) {
        if (value < 999.95)
            break;
        value /= 1000;
        unit = next;
    }
    // A round number needs no decimal.
    QString number = QString::number(value, 'f', 1);
    if (number.endsWith(QLatin1String(".0")))
        number.chop(2);
    return number.replace(QLatin1Char('.'), decimalMark()) + QLatin1Char(' ') + QLatin1String(unit);
}

QSize media::box(const QSize &picture, bool wide)
{
    if (picture.isEmpty())
        return UNKNOWN;
    const Box &limits = wide ? WIDE : NARROW;
    const double ratio = double(picture.height()) / picture.width();
    const double width = std::max(std::min(std::clamp<double>(picture.width(), limits.least, limits.most), limits.tall / ratio), limits.least);
    return {int(std::lround(width)), int(std::lround(std::clamp(width * ratio, LEAST_HEIGHT, limits.tall)))};
}

QString media::fileIcon(const QString &mime)
{
    const auto has = [&mime](const QStringList &words) { return std::any_of(words.begin(), words.end(), [&mime](const QString &word) { return mime.contains(word); }); };
    static const QStringList office{"pdf", "msword", "officedocument", "opendocument", "ms-excel", "ms-powerpoint", "rtf", "epub"};
    static const QStringList packed{"zip", "tar", "compress", "7z", "rar", "bzip", "package", "archive", "x-deb", "x-rpm", "iso9660", "disk"};
    static const QStringList plain{"json", "xml", "yaml", "script", "sql"};
    const QString family = mime.section(QLatin1Char('/'), 0, 0);
    if (family == QLatin1String("image"))
        return QStringLiteral("pictures");
    if (family == QLatin1String("audio"))
        return QStringLiteral("music");
    if (family == QLatin1String("video"))
        return QStringLiteral("film");
    if (has(office))
        return QStringLiteral("file");
    if (has(packed))
        return QStringLiteral("package");
    if (family == QLatin1String("text") || has(plain))
        return QStringLiteral("text");
    return QStringLiteral("file");
}

QString media::typeName(const QString &name, const QString &mime)
{
    if (const qsizetype dot = name.lastIndexOf(QLatin1Char('.')); dot > 0)
        if (const QString extension = name.mid(dot + 1); isShort(extension))
            return extension.toUpper();
    QString type = mime.section(QLatin1Char(';'), 0, 0).section(QLatin1Char('/'), 1, 1);
    if (type.startsWith(QLatin1String("x-")))
        type.remove(0, 2);
    return type == QLatin1String("octet-stream") ? QString() : type.toUpper();
}

QString media::note(const State &state, const QJsonObject &content)
{
    switch (state.view) {
    case View::Here:
        return {};
    case View::Waiting:
    case View::Downloading:
        return percentText(state);
    case View::Failed:
        return text("Could not download");
    case View::Gone:
        return text("No longer on the server");
    case View::NotHere:
        break;
    }
    return sizeText(content["size"].toInteger());
}

QString media::fileLine(const State &state, const QJsonObject &content)
{
    const qint64 size = content["size"].toInteger();
    if (state.view == View::Failed || state.view == View::Gone)
        return note(state, content);
    if (state.coming()) {
        const QString percent = percentText(state);
        return percent.isEmpty() ? state.up ? text("Sending") : text("Downloading…") : textWith2("{} of {}", percent, sizeText(state.total > 0 ? state.total : size));
    }
    QStringList parts{typeName(content["file_name"].toString(), content["mime"].toString()), sizeText(size)};
    parts.removeAll(QString());
    return parts.join(QStringLiteral(" · "));
}

QString media::caption(const State &state, const QJsonObject &content)
{
    const qint64 ms = content["duration_ms"].toInteger();
    const QString length = ms > 0 ? clock(ms) : QString(), size = sizeText(content["size"].toInteger());
    switch (state.view) {
    case View::Waiting:
    case View::Downloading:
        return QStringList{state.up ? text("Sending") : text("Downloading…"), percentText(state)}.join(QLatin1Char(' ')).trimmed();
    case View::Failed:
    case View::Gone:
        return note(state, content);
    case View::Here:
        return length.isEmpty() ? size : length;
    case View::NotHere:
        break;
    }
    return length.isEmpty() || size.isEmpty() ? length + size : length + QStringLiteral(" · ") + size;
}

bool media::isSilent(const QString &error)
{
    return error == QLatin1String("Cancelled") || error == QLatin1String("The file is no longer on the server");
}
