// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#include "Album.h"

#include "Messages.h"

#include <QJsonArray>
#include <algorithm>

namespace {

// Pictures that have a place of their own. The last of them says how many more
// there are.
constexpr int CELLS = 6;

// The album a message is a part of. A sticker stands on its own, and so does
// what is no file any more.
QString albumOf(const QJsonObject &message)
{
    const QString album = message["album"].toString();
    return !album.isEmpty() && messages::isMedia(message) && messages::kindOf(message) != QLatin1String("sticker") ? album : QString();
}

// The reactions to all the parts, each once.
QJsonArray reactionsTo(const QList<QJsonObject> &parts)
{
    QList<QJsonObject> all;
    for (const QJsonObject &part : parts) {
        const QJsonArray reactions = part["reactions"].toArray();
        for (const QJsonValue &one : reactions) {
            const auto known = std::find_if(all.begin(), all.end(), [&one](const QJsonObject &other) { return other["emoji"] == one["emoji"]; });
            if (known == all.end()) {
                all.append(one.toObject());
                continue;
            }
            (*known)["count"] = (*known)["count"].toInt() + one["count"].toInt();
            (*known)["mine"] = (*known)["mine"].toBool() || one["mine"].toBool();
        }
    }
    QJsonArray out;
    for (const QJsonObject &one : std::as_const(all))
        out.append(one);
    return out;
}

} // namespace

bool album::goesOn(const QJsonObject &before, const QJsonObject &message)
{
    const QString album = albumOf(message);
    return !album.isEmpty() && album == albumOf(before) && before["outgoing"].toBool() == message["outgoing"].toBool() && before["sender"] == message["sender"]
        && messages::dayOf(before["ts"].toInteger()) == messages::dayOf(message["ts"].toInteger());
}

QString album::worst(const QList<QJsonObject> &parts)
{
    static const QStringList ranks{QStringLiteral("failed"), QStringLiteral("pending"), QStringLiteral("sent"), QStringLiteral("delivered"), QStringLiteral("read")};
    qsizetype least = ranks.size();
    for (const QJsonObject &part : parts)
        if (const qsizetype rank = ranks.indexOf(part["status"].toString()); rank >= 0)
            least = std::min(least, rank);
    return ranks.value(least);
}

QJsonObject album::together(const QList<QJsonObject> &parts)
{
    if (parts.isEmpty())
        return {};
    QJsonObject whole = parts.first(), content = whole["content"].toObject();
    const auto first = [&parts](const auto &has) {
        const auto at = std::find_if(parts.begin(), parts.end(), has);
        return at == parts.end() ? QJsonObject() : *at;
    };
    content["caption"] = messages::bodyOf(first([](const QJsonObject &part) { return !messages::bodyOf(part).isEmpty(); }));
    whole["content"] = content;
    whole["ts"] = parts.last()["ts"];
    whole["status"] = worst(parts);
    whole["edited"] = std::any_of(parts.begin(), parts.end(), [](const QJsonObject &part) { return part["edited"].toBool(); });
    whole["reactions"] = reactionsTo(parts);
    if (const QJsonObject answer = first([](const QJsonObject &part) { return !part["reply_to"].toString().isEmpty(); }); !answer.isEmpty()) {
        whole["reply_to"] = answer["reply_to"];
        whole["reply"] = answer["reply"];
    }
    // Of those that were not sent, the first that says why; and of those that
    // wait, what the first one waits for.
    whole["error"] = first([](const QJsonObject &part) { return messages::isFailed(part) && !part["error"].toString().isEmpty(); })["error"];
    whole["send"] = first(messages::isWaiting)["send"];
    return whole;
}

album::Captions album::captions(const QList<QJsonObject> &pictures, const QList<QJsonObject> &files)
{
    const auto of = [](const QList<QJsonObject> &parts) {
        QStringList out;
        for (const QJsonObject &part : parts)
            out.append(messages::bodyOf(part));
        return out;
    };
    const auto written = [](const QStringList &texts) {
        QStringList out = texts;
        out.removeAll(QString());
        return out;
    };
    const QStringList own = of(files), above = written(of(pictures)), all = above + written(own);
    if (all.size() > 1)
        return {own, above.value(0)};
    return {QStringList(files.size(), QString()), all.value(0)};
}

QJsonObject album::reacted(const QList<QJsonObject> &parts, const QString &emoji)
{
    for (const bool mine : {true, false})
        for (const QJsonObject &part : parts) {
            const QJsonArray reactions = part["reactions"].toArray();
            for (const QJsonValue &one : reactions)
                if (one["emoji"].toString() == emoji && (one["mine"].toBool() || !mine))
                    return part;
        }
    return {};
}

QList<album::Cell> album::layout(int n, int width, int own)
{
    const int base = std::min(width, own);
    QList<Cell> cells;
    // Returns where the next row begins.
    const auto row = [&](int of, int y) {
        const int side = (base - GAP * (of - 1)) / of;
        // The pixels that are left over go one to each.
        const auto start = [&](int i) { return i * (width + GAP) / of; };
        for (int i = 0; i < of; ++i)
            cells.append({start(i), y, start(i + 1) - GAP - start(i), side});
        return y + side + GAP;
    };
    if (n <= 0)
        return cells;
    if (n <= 2) {
        row(n, 0);
    } else if (n == 3) {
        // One large, and two beside it that are as high together.
        const int side = (base - 2 * GAP) / 3, x = width - side;
        cells = {{0, 0, x - GAP, 2 * side + GAP}, {x, 0, side, side}, {x, side + GAP, side, side}};
    } else {
        const int next = row(n < CELLS ? 2 : 3, 0);
        row(n == 4 ? 2 : 3, next);
    }
    if (n > CELLS)
        cells.last().more = n - CELLS;
    return cells;
}

int album::height(const QList<Cell> &cells)
{
    int out = 0;
    for (const Cell &cell : cells)
        out = std::max(out, cell.y + cell.h);
    return out;
}

int album::corners(const Cell &cell, int width, int height)
{
    const bool left = cell.x == 0, right = cell.x + cell.w == width, top = cell.y == 0, bottom = cell.y + cell.h == height;
    return (left && top ? TopLeft : 0) | (right && top ? TopRight : 0) | (left && bottom ? BottomLeft : 0) | (right && bottom ? BottomRight : 0);
}
