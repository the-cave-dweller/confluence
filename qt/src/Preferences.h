// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#pragma once
#include "Cameras.h"
#include "Pages.h"

#include <QObject>
#include <QVariantMap>
#include <functional>

class Accounts;
class Link;
class Settings;
class Storage;

// `Preferences` in QML: what the settings screen shows. Which rows there are is
// for `pages` to say; here each gets its value and its words. A row changes its
// setting with `Settings.set` and its own name.
class Preferences : public QObject
{
    Q_OBJECT
    // The ids of the pages, in the order of the index, and each by its id:
    // {title, icon, summary, standing}. `standing` is `rows`, `away`, `older`
    // or `waiting`.
    Q_PROPERTY(QStringList pages READ pages NOTIFY changed)
    Q_PROPERTY(QVariantMap about READ about NOTIFY changed)
    // Each row there is by its name: {note, greyed}, with `on` for a switch,
    // and `value` and `ways`, [{value, title}], for one with something to
    // choose from. Rules for downloads have a `summary`.
    Q_PROPERTY(QVariantMap rows READ rows NOTIFY changed)
    // The ids of the accounts, in the order linked, and each by its id: {name,
    // address, network, icon, color, light, word, problem, signIn, networks,
    // rows}. `networks` are those behind it: {name, icon, color, light, word,
    // detail}.
    Q_PROPERTY(QStringList accountIds READ accountIds NOTIFY changed)
    Q_PROPERTY(QVariantMap accounts READ accounts NOTIFY changed)
    // Whether the daemon can be ended now: no call would be cut.
    Q_PROPERTY(bool replaceable MEMBER replaceable_ NOTIFY replaceableChanged)

public:
    Preferences(Link *link, Accounts *accounts, Settings *settings, Storage *storage, QObject *parent = nullptr);

    QStringList pages() const { return shown().pages; }
    QVariantMap about() const { return shown().about; }
    QVariantMap rows() const { return shown().rows; }
    QStringList accountIds() const { return shown().accountIds; }
    QVariantMap accounts() const { return shown().accounts; }

    // What a change has to ask first: {title, text}, both empty when nothing.
    Q_INVOKABLE QVariantMap question(const QString &row, const QVariant &chosen) const;
    // Finds out which cameras there are now, for the row that chooses one.
    Q_INVOKABLE void lookForCameras();
    // Finds out whether there is a call, for `replaceable`, and does so again
    // at whatever happens to one, until the connection ends.
    Q_INVOKABLE void lookForCalls();
    // Has the one that is installed take the place of the daemon, if there is
    // still no call.
    Q_INVOKABLE void replaceDaemon();

Q_SIGNALS:
    void changed();
    void replaceableChanged();

private:
    struct Shown {
        QStringList pages, accountIds;
        QVariantMap about, rows, accounts;
    };
    // Worked out when it is looked at, once for every change.
    const Shown &shown() const;
    pages::Facts facts() const;
    QVariantMap row(const pages::Line &line, const QJsonObject &settings) const;
    QVariantMap account(const QJsonObject &account, const pages::Facts &facts) const;
    // Nothing is `replaceable` until the answer.
    void askForCalls(const std::function<void(bool none)> &done);
    void setReplaceable(bool replaceable);

    Link *link_;
    Accounts *accounts_;
    Settings *settings_;
    Storage *storage_;
    mutable std::optional<Shown> shown_;
    // Nothing until they were looked for.
    std::optional<QList<Camera>> cameras_;
    bool replaceable_ = false, looking_ = false;
    // Counts the questions for the calls: only the last answer matters.
    int turn_ = 0;
};
