// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#pragma once
#include "ChatList.h"
#include "NewChat.h"

#include <QJsonObject>
#include <QObject>
#include <QVariantList>
#include <QVariantMap>
#include <functional>

class Conversation;
class Link;

// `Adding` in QML: bringing people into the group on screen. First the contacts
// who are not in it yet, and after that those who do not let others add them and
// can only be invited.
class Adding : public QObject
{
    Q_OBJECT
    Q_PROPERTY(People *people READ people CONSTANT)
    // The daemon was asked to bring them in, and did not answer yet.
    Q_PROPERTY(bool busy MEMBER busy_ NOTIFY changed)
    // Whether somebody is chosen.
    Q_PROPERTY(bool complete READ complete NOTIFY changed)
    // [{contact, name, avatar}] of those who can only be invited. Once there is
    // one, the contacts are of no use. And how it goes with their invitations,
    // by the id of the contact: `busy`, `sent` or nothing.
    Q_PROPERTY(QVariantList invited READ invited NOTIFY invitedChanged)
    Q_PROPERTY(QVariantMap invitations READ invitations NOTIFY invitationsChanged)
public:
    Adding(Link *link, Conversation *chat, QObject *parent = nullptr);

    People *people() { return &people_; }
    bool complete() const { return !busy_ && !people_.members().isEmpty(); }
    QVariantList invited() const { return invited_; }
    QVariantMap invitations() const { return invitations_; }

    // The sheet comes up, over the page about the group on screen, and goes.
    // What was asked for goes on: what comes of it is told in `toast`.
    Q_INVOKABLE void open();
    Q_INVOKABLE void close();
    Q_INVOKABLE void add();
    Q_INVOKABLE void invite(const QString &contact);

Q_SIGNALS:
    void changed();
    void invitedChanged();
    void invitationsChanged();
    // All is done, or the group cannot have anybody added any more: the sheet
    // is to go.
    void done();
    void toast(const QString &text);

private:
    void finish();
    void ask(const QJsonObject &action, const std::function<void(const QJsonObject &result, const QString &error)> &told);
    void note(const QString &contact, const QString &state);
    void again(const ChatKey &group);

    Link *link_;
    Conversation *chat_;
    People people_;
    QVariantList invited_;
    QVariantMap invitations_;
    // The group, by the id that it has now.
    ChatKey group_;
    bool open_ = false, busy_ = false;
    // Which time it is open: the answers to what was asked before that find
    // another sheet, or none.
    int turn_ = 0;
};
