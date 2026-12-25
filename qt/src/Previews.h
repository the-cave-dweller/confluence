// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#pragma once
#include <QHash>
#include <QJsonObject>
#include <QSize>
#include <QStringList>

// What a link looks like, and how large its picture is, if it can be shown.
struct Card {
    QString site, title, description, picture;
    QSize size;
    bool operator==(const Card &) const = default;
};

// What is known of the links that were seen since the program began. The daemon
// is asked for the first link of each text, once, and only while the user wants
// to know: the site learns of it.
class Previews
{
public:
    // The link of a message that is shown under it: the first one of its text.
    static QString linkOf(const QJsonObject &message);
    // Whether there is anything to show: the name of a site alone tells no more
    // than the link does.
    static bool saysSomething(const Card &card);

    // Whether the user wants them. Says whether that is news.
    bool want(bool wanted);
    bool areWanted() const { return wanted_; }
    // The links of these messages, which are on screen, that nobody asked for
    // yet. They count as asked for from now on, whatever comes of it.
    QStringList ask(const QList<QJsonObject> &seen);
    // The answer for a link. Says whether there is something to show.
    bool came(const QString &link, const Card &card);
    // What to show under a message, if anything.
    const Card *cardOf(const QJsonObject &message) const { return wanted_ ? known(message) : nullptr; }
    // The same while they are wanted.
    const Card *known(const QJsonObject &message) const;

private:
    bool wanted_ = false;
    // The links that were asked for, and what came of it.
    QHash<QString, Card> asked_;
};
