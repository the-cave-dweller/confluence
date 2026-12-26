// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#include "Choices.h"

#include "Texts.h"

#include <algorithm>

namespace {

// In all of them zero is no limit.
const QList<int> DAYS{0, 1, 3, 7, 30, 90}, CEILINGS{0, 500, 1024, 2048, 5120}, SIZES{1, 2, 5, 10, 25, 50, 100, 0};

bool isAged(const QString &row)
{
    return row.startsWith(QLatin1String("storage.")) && row.endsWith(QLatin1String("_days"));
}

bool isCeiling(const QString &row)
{
    return row == QLatin1String("storage.max_mb");
}

bool isSize(const QString &row)
{
    return row.startsWith(QLatin1String("auto_download.")) && row.endsWith(QLatin1String(".max_mb"));
}

// Zero counts as more than any other.
bool isLess(int a, int b)
{
    return a != 0 && (b == 0 || a < b);
}

template<typename Name>
QList<choices::Way> ways(QList<int> all, const QJsonValue &now, Name name)
{
    if (const int own = std::max(0, now.toInt()); !all.contains(own)) {
        const bool lastIsNone = all.last() == 0;
        const auto next = std::find_if(all.begin(), all.end(), [&](int one) { return one > own || (lastIsNone && one == 0); });
        all.insert(next, own);
    }
    QList<choices::Way> out;
    for (const int one : std::as_const(all))
        out.append({one, name(one)});
    return out;
}

QString megabytes(int size)
{
    return QStringLiteral("%1 MB").arg(size);
}

// How long `days` is, in the words of the list.
QString period(int days)
{
    switch (days) {
    case 1:
        return text("1 day");
    case 3:
        return text("3 days");
    case 7:
        return text("1 week");
    case 30:
        return text("1 month");
    case 90:
        return text("3 months");
    default:
        return textWith("{} days", QString::number(days));
    }
}

} // namespace

namespace choices {

QString daysName(int days)
{
    switch (days) {
    case 0:
        return text("Never");
    case 1:
        return text("After 1 day");
    case 3:
        return text("After 3 days");
    case 7:
        return text("After 1 week");
    case 30:
        return text("After 1 month");
    case 90:
        return text("After 3 months");
    default:
        return textWith("After {} days", QString::number(days));
    }
}

QString ceilingName(int size)
{
    if (size == 0)
        return text("No limit");
    return size % 1024 == 0 ? QStringLiteral("%1 GB").arg(size / 1024) : megabytes(size);
}

QString sizeName(int size)
{
    return size == 0 ? text("No limit") : megabytes(size);
}

QString agedName(const QString &row)
{
    if (row == QLatin1String("storage.images_days"))
        return text("Pictures");
    if (row == QLatin1String("storage.videos_days"))
        return text("Videos");
    if (row == QLatin1String("storage.voice_days"))
        return text("Voice messages and audio");
    return text("Files");
}

QList<Way> cameras(const std::optional<QList<Camera>> &there, const QJsonValue &now)
{
    const QString last = QStringLiteral("last"), chosen = now.toString(last);
    QList<Way> out{{last, text("Last used")}};
    for (const Camera &camera : there.value_or(QList<Camera>()))
        out.append({camera.id, camera.name});
    if (std::none_of(out.begin(), out.end(), [&](const Way &way) { return way.value == chosen; }))
        out.append({chosen, there ? textWith("{} (not connected)", chosen) : QStringLiteral("…")});
    return out;
}

QList<Way> of(const QString &row, const QJsonValue &now)
{
    if (row == QLatin1String("notifications.groups"))
        return {{QStringLiteral("all"), text("Every message")}, {QStringLiteral("mentions"), text("Only mentions and replies")}, {QStringLiteral("none"), text("No group")}};
    // By itself it does where there is a keyboard to write with.
    if (row == QLatin1String("composer.enter_sends"))
        return {{QStringLiteral("auto"), text("Automatic")}, {QStringLiteral("on"), text("Always")}, {QStringLiteral("off"), text("Never")}};
    if (isAged(row))
        return ways(DAYS, now, daysName);
    if (isCeiling(row))
        return ways(CEILINGS, now, ceilingName);
    if (isSize(row))
        return ways(SIZES, now, sizeName);
    return {};
}

Question question(const QString &row, const QJsonValue &now, const QJsonValue &chosen)
{
    if ((!isAged(row) && !isCeiling(row)) || !isLess(chosen.toInt(), now.toInt()))
        return {};
    const QString stay = text("Messages stay. Files are downloaded again when you open them, if the network still has them.");
    if (isCeiling(row))
        return {textWith("Delete the oldest files now and from now on, to stay under {}?", ceilingName(chosen.toInt())), stay};
    return {textWith("Delete files older than {} now and from now on?", period(chosen.toInt())), agedName(row) + QStringLiteral("\n\n") + stay};
}

} // namespace choices
