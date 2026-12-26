// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#include "Adding.h"

#include "Conversation.h"
#include "Details.h"
#include "Explain.h"
#include "Link.h"
#include "Log.h"
#include "Texts.h"

#include <QHash>
#include <QJsonArray>
#include <QSet>
#include <algorithm>

Adding::Adding(Link *link, Conversation *chat, QObject *parent)
    : QObject(parent)
    , link_(link)
    , chat_(chat)
    , people_(link)
{
    connect(&people_, &People::chosenChanged, this, &Adding::changed);
    connect(chat, &Conversation::chatChanged, this, [this] {
        if (!open_)
            return;
        if (chat_->is(group_))
            group_ = chat_->key();
        else
            finish();
    });
    connect(chat, &Conversation::headerChanged, this, [this] {
        // Nobody is brought in from outside.
        if (open_ && chat_->is(group_) && chat_->raw()["membership"].toString(QStringLiteral("member")) != QLatin1String("member"))
            finish();
    });
}

void Adding::open()
{
    close();
    open_ = true;
    group_ = chat_->key();
    QSet<QString> inside;
    const QJsonArray members = chat_->details()["members"].toArray();
    for (const QJsonValue &member : members)
        for (const char *what : {"id", "detail"})
            if (const QString known = member[QLatin1String(what)].toString(); !known.isEmpty())
                inside.insert(known);
    people_.leaveOut(inside);
    people_.setQuery({});
    people_.show(group_.first);
}

void Adding::close()
{
    open_ = busy_ = false;
    ++turn_;
    invited_.clear();
    invitations_.clear();
    people_.setQuery({});
    people_.show({});
    Q_EMIT changed();
    Q_EMIT invitedChanged();
    Q_EMIT invitationsChanged();
}

// What is in the sheet stays while it goes away: `close` empties it.
void Adding::finish()
{
    open_ = false;
    ++turn_;
    Q_EMIT done();
}

void Adding::ask(const QJsonObject &action, const std::function<void(const QJsonObject &, const QString &)> &told)
{
    link_->request({{"method", "administer"}, {"account", group_.first}, {"chat", group_.second}, {"action", action}}, this,
        [told](const QJsonObject &answer, const QString &error) {
            if (!error.isEmpty())
                qCWarning(LOG) << "[details] adding to a group:" << error;
            told(answer["result"].toObject(), error);
        });
}

// Asks who is in the group by now, if it is the one on screen.
void Adding::again(const ChatKey &group)
{
    if (chat_->is(group))
        chat_->askDetails();
}

void Adding::add()
{
    const QStringList chosen = people_.members();
    if (!open_ || busy_ || chosen.isEmpty())
        return;
    busy_ = true;
    Q_EMIT changed();
    QHash<QString, QString> names;
    for (const QString &one : chosen)
        names.insert(one, people_.nameOf(one));
    ask({{"do", "add"}, {"users", QJsonArray::fromStringList(chosen)}, {"history", false}},
        [this, names, group = group_, turn = turn_](const QJsonObject &result, const QString &error) {
            const bool shown = open_ && turn == turn_;
            if (shown) {
                busy_ = false;
                Q_EMIT changed();
            }
            if (!error.isEmpty()) {
                Q_EMIT toast(explain(error, "Could not add the person"));
                return;
            }
            again(group);
            const QString refused = details::refusals(result, [&names](const QString &id) { return names.value(id); });
            const QJsonArray invite = result["invite"].toArray();
            // Without anybody in it, it stays to choose others.
            const bool nobody = invite.isEmpty() && !refused.isEmpty() && result["refused"].toArray().size() >= names.size();
            if (!refused.isEmpty())
                Q_EMIT toast(refused);
            if (!shown) {
                for (const QJsonValue &one : invite)
                    Q_EMIT toast(textWith("{} can only be invited", one["name"].toString()));
            } else if (!invite.isEmpty()) {
                for (const QJsonValue &one : invite)
                    invited_.append(QVariantMap{{"contact", one["id"].toString()}, {"name", one["name"].toString()}, {"avatar", one["avatar"].toString()}});
                Q_EMIT invitedChanged();
            } else if (!nobody) {
                finish();
            }
        });
}

void Adding::note(const QString &contact, const QString &state)
{
    invitations_[contact] = state;
    Q_EMIT invitationsChanged();
}

void Adding::invite(const QString &contact)
{
    const auto at = std::find_if(invited_.cbegin(), invited_.cend(), [&contact](const QVariant &one) { return one.toMap()["contact"].toString() == contact; });
    if (at == invited_.cend() || !invitations_.value(contact).toString().isEmpty())
        return;
    const QString name = at->toMap()["name"].toString();
    note(contact, QStringLiteral("busy"));
    ask({{"do", "invite"}, {"users", QJsonArray{contact}}}, [this, contact, name, group = group_, turn = turn_](const QJsonObject &result, const QString &error) {
        const QString refused = error.isEmpty() ? details::refusals(result, [&name](const QString &) { return name; }) : explain(error, "Could not send the invitation");
        if (refused.isEmpty())
            again(group);
        else
            Q_EMIT toast(refused);
        if (open_ && turn == turn_)
            note(contact, refused.isEmpty() ? QStringLiteral("sent") : QString());
    });
}
