// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#pragma once
#include <QJsonArray>
#include <QJsonObject>
#include <QList>
#include <QString>
#include <QStringList>
#include <optional>

// Which pages and rows the settings have, by what the daemon can do and what
// is set. A row the daemon has no use for is not there. One that waits for
// another row is there, greyed, and says what it waits for.
namespace pages {

// In the order of the index: `general`, `notifications`, `media`, `storage`,
// `privacy`, `appearance` and `accounts`.
const QStringList &ids();
QString title(const QString &page);
QString icon(const QString &page);

// Everything that decides which rows there are.
struct Facts {
    // What the daemon can do. Nothing while there is none.
    std::optional<QStringList> features;
    // Empty until the daemon told them.
    QJsonObject settings;
    QJsonArray accounts;
    // `usage` of what the storage takes, once it is known.
    std::optional<QJsonObject> usage;
    // Also the rows that need an account of another network. For tests.
    bool everyRow = false;
    // How many cameras there are. Nothing until they were looked for.
    std::optional<qsizetype> cameras = std::nullopt;

    bool has(const char *feature) const { return features && features->contains(QLatin1String(feature)); }
};

// A row as it is now. The name of one that is a setting is that of the setting,
// like `storage.images_days`.
struct Line {
    QString row;
    // What it says under its title instead of the usual.
    QString note;
    // It cannot be used, and the note says why.
    bool greyed = false;
    bool operator==(const Line &) const = default;
};

struct Sheet {
    enum Standing {
        // Nobody answers as the daemon.
        Away,
        // The daemon is of a version without settings.
        Older,
        // The settings are on their way.
        Waiting,
        // It has its rows; without any, there is no such page.
        Rows,
    };
    Standing standing = Rows;
    QList<Line> lines = {};
    bool operator==(const Sheet &) const = default;
};

Sheet sheet(const QString &page, const Facts &facts);
// The pages of the index: those with something in them.
QStringList offered(const Facts &facts);
// What the page of one account holds.
QList<Line> account(const QString &id, const Facts &facts);

// What a row is set to. An account nobody touched has everything on.
QJsonValue value(const QString &row, const QJsonObject &settings);
// Whether an account is connected, or paused by the user.
bool connects(const QString &account, const QJsonObject &settings);

// What the index says under the name of a page.
QString summary(const QString &page, const Facts &facts);
// How many accounts there are, and how many need something from the user.
QString accountsSummary(const QJsonArray &accounts);

// A rule for automatic downloads in one line, and the names of the kinds of
// files it lets through.
QString ruleSummary(const QJsonObject &rule);
QString kinds(const QJsonObject &rule);

} // namespace pages
