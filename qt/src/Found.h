// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#pragma once
#include "Paging.h"

#include <QAbstractListModel>
#include <QJsonObject>
#include <QTimer>

class Conversation;
class Link;

// The part of a text around the first place where a query is in it, in one
// line.
struct Excerpt {
    QString line;
    // Where the match is in it; none when it is not there.
    qsizetype from = -1, length = 0;
    // Letters count the same in upper and in lower case. No more than `before`
    // of them go before the match.
    static Excerpt of(const QString &text, const QString &query, qsizetype before = 24);
    // As styled text, with the match in bold. What is written is no markup.
    QString styled() const;
    bool operator==(const Excerpt &) const = default;
};

// `Found` in QML: the messages of the conversation on screen with some words in
// them, the newest first.
class Found : public QAbstractListModel
{
    Q_OBJECT
    Q_PROPERTY(QString query READ query WRITE setQuery NOTIFY queryChanged)
    Q_PROPERTY(bool loading READ loading NOTIFY stateChanged)
    // Something was looked for and is nowhere.
    Q_PROPERTY(bool nothing READ nothing NOTIFY stateChanged)
public:
    enum Role { MessageRole = Qt::UserRole + 1, WhoRole, WhenRole, TextRole };

    Found(Link *link, Conversation *chat, QObject *parent = nullptr);

    QString query() const { return query_; }
    void setQuery(const QString &query);
    bool loading() const { return back_.asking() || wait_.isActive(); }
    bool nothing() const { return items_.isEmpty() && !query_.isEmpty() && back_.ended(); }
    // Asks for the next page, if there may be one and none is on its way.
    Q_INVOKABLE void more();

    int rowCount(const QModelIndex &parent = {}) const override { return parent.isValid() ? 0 : int(items_.size()); }
    QVariant data(const QModelIndex &index, int role) const override;
    QHash<int, QByteArray> roleNames() const override;

    // How long after the last letter it is looked for. Tests shorten it.
    static inline int waitMs = 250;

Q_SIGNALS:
    void queryChanged();
    void stateChanged();
    // A page came; there may be room on screen for more.
    void paged();
    void toast(const QString &text);

private:
    void hear(const QJsonObject &event);
    void take(const QString &message);
    void clear();
    void lookAgain();

    Link *link_;
    Conversation *chat_;
    QString query_;
    QList<QJsonObject> items_;
    Back back_;
    QTimer wait_;
    // Goes up with every query, so that late answers are dropped.
    int turn_ = 0;
};
