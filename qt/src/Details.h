// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#pragma once
#include "ChatList.h"
#include "Members.h"

#include <QJsonArray>
#include <QJsonObject>
#include <QObject>
#include <QStringList>
#include <QVariantList>
#include <functional>
#include <optional>

class Accounts;
class ChatActs;
class ChatList;
class Conversation;
class Link;

// The page about a chat, as far as it can be told without a screen: who it is or
// who is in it, what can be set for it, and at its end what loses something.
// What is not known of a chat, or is not possible with it, is not there.
namespace details {

// Whether the daemon has a feature.
using Has = std::function<bool(const QString &)>;

// The parts of the page, in their order.
enum class Section {
    // What a group is about.
    Topic,
    // The number, the name or the address somebody is known by.
    Address,
    // What somebody says of themselves.
    About,
    // Whether they are there.
    Presence,
    Media,
    Mute,
    Keep,
    Search,
    Members,
    // What loses something.
    Danger,
};
// The name of a part in QML.
QString name(Section section);

// Whether there is a page about the chats of an account.
bool offered(const QJsonObject &account, const Has &has);
// Whether something that is done to a group is possible. Not from outside.
bool may(const QJsonObject &account, const QJsonObject &chat, const char *what, const Has &has);
// `details` is what the daemon knows of the chat, and empty before it said so.
QList<Section> sections(const QJsonObject &account, const QJsonObject &chat, const QJsonObject &details, const Has &has);

// Whether an address is a number to call, however it is written.
bool isNumber(const QString &address);
// What the network refused of something that was asked for several, each with
// its reason; empty when it refused nothing. `name` gives what somebody is
// called, by their id.
QString refusals(const QJsonObject &result, const std::function<QString(const QString &)> &name);
// What is asked for when a text was written that takes the place of the one
// there was. Nothing when it says the same, and a name is never empty.
std::optional<QString> change(const QString &before, const QString &written, bool mayBeEmpty);

// A text the user can change. While the daemon is asked, and until it says
// something else than before, it is what the user wrote.
class Line
{
public:
    // What the daemon says.
    void tell(const QString &value);
    void ask(const QString &wanted) { wanted_ = wanted, busy_ = true, kept_ = false, before_ = value_; }
    void settle(bool done) { busy_ = false, kept_ = done && value_ == before_; }
    QString value() const { return value_; }
    QString shown() const { return busy_ || kept_ ? wanted_ : value_; }
    bool busy() const { return busy_; }

private:
    QString value_, wanted_, before_;
    bool busy_ = false, kept_ = false;
};

} // namespace details

// `ChatInfo` in QML: the page about the chat on screen, and what is done to it
// from there. Nothing changes before the daemon says so.
class ChatDetails : public QObject
{
    Q_OBJECT
    // Whether there is such a page.
    Q_PROPERTY(bool offered READ offered NOTIFY changed)
    // The names of its parts.
    Q_PROPERTY(QStringList sections READ sections NOTIFY sectionsChanged)
    Q_PROPERTY(QString name READ name NOTIFY changed)
    // Over which network and through which account it goes.
    Q_PROPERTY(QString connection READ connection NOTIFY changed)
    Q_PROPERTY(QString networkIcon READ networkIcon NOTIFY changed)
    // Of a group, and what a person says of themselves.
    Q_PROPERTY(QString topic READ topic NOTIFY changed)
    Q_PROPERTY(QString about READ about NOTIFY changed)
    Q_PROPERTY(QString address READ address NOTIFY changed)
    // Whether that is a number: the others say by themselves what they are.
    Q_PROPERTY(bool numbered READ numbered NOTIFY changed)
    Q_PROPERTY(QString presence READ presence NOTIFY changed)
    Q_PROPERTY(bool muted READ muted NOTIFY changed)
    // Whether the user may change the name and the topic, and bring somebody
    // in; and whether one of those is on its way.
    Q_PROPERTY(bool renames READ renames NOTIFY changed)
    Q_PROPERTY(bool describes READ describes NOTIFY changed)
    Q_PROPERTY(bool adds READ adds NOTIFY changed)
    Q_PROPERTY(bool naming READ naming NOTIFY changed)
    Q_PROPERTY(bool describing READ describing NOTIFY changed)
    Q_PROPERTY(MemberList *members READ members CONSTANT)
    // How many there are, and that not all of them are listed; empty when they
    // are.
    Q_PROPERTY(QString heading READ heading NOTIFY changed)
    Q_PROPERTY(QString note READ note NOTIFY changed)
    // [{name, text, icon, danger}]: the entries at its end, which `ChatMenu`
    // runs.
    Q_PROPERTY(QVariantList danger READ danger NOTIFY dangerChanged)
public:
    ChatDetails(Link *link, Accounts *accounts, ChatList *chats, Conversation *chat, ChatActs *acts, QObject *parent = nullptr);

    bool offered() const;
    QStringList sections() const { return sections_; }
    QString name() const { return name_.shown(); }
    QString connection() const;
    QString networkIcon() const;
    QString topic() const { return topic_.shown(); }
    QString about() const;
    QString address() const;
    bool numbered() const { return details::isNumber(address()); }
    QString presence() const;
    bool muted() const;
    bool renames() const { return may("admin.name"); }
    bool describes() const { return may("admin.description"); }
    bool adds() const { return may("admin.add"); }
    bool naming() const { return name_.busy(); }
    bool describing() const { return topic_.busy(); }
    MemberList *members() { return &members_; }
    QString heading() const;
    QString note() const;
    QVariantList danger() const { return danger_; }

    // The page comes up, and it goes.
    Q_INVOKABLE void open();
    Q_INVOKABLE void close() { open_ = false; }
    // Asks who is there by now.
    Q_INVOKABLE void ask();

    // What was written as the name or as the topic.
    Q_INVOKABLE void rename(const QString &written);
    Q_INVOKABLE void describe(const QString &written);
    // [{name, text, icon, danger}]: what can be done with a member.
    Q_INVOKABLE QVariantList actsOf(const QString &member) const;
    // {title, text, action}, or nothing when it is done at once.
    Q_INVOKABLE QVariantMap questionOf(const QString &member, const QString &act) const;
    // Does it, if the chat is still the one on screen and it can still be done.
    Q_INVOKABLE void run(const QString &account, const QString &chat, const QString &member, const QString &act);

Q_SIGNALS:
    void changed();
    void sectionsChanged();
    void dangerChanged();
    // A conversation with a member alone is there, and to be shown.
    void begun(const QString &account, const QString &chat);
    void toast(const QString &text);

private:
    bool has(const QString &feature) const;
    bool may(const char *what) const;
    QJsonObject account() const;
    // The act of that name with a member, if it can be done now.
    std::optional<members::Act> find(const QString &member, const QString &act) const;
    void renew();
    void refresh();
    void write(details::Line &line, const QString &written, bool topic);
    void administer(const QJsonObject &member, const QJsonObject &action);
    void writeTo(const QJsonObject &member);

    Link *link_;
    Accounts *accounts_;
    ChatList *chats_;
    Conversation *chat_;
    ChatActs *acts_;
    MemberList members_;
    details::Line name_, topic_;
    QStringList sections_;
    QVariantList danger_;
    // Which chat this is about. It goes up with every other one, so that late
    // answers are dropped.
    ChatKey key_;
    int turn_ = 0;
    bool open_ = false;
};
