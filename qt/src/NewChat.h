// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#pragma once
#include <QAbstractListModel>
#include <QJsonArray>
#include <QJsonObject>
#include <QList>
#include <QSet>
#include <QVariantList>

class Accounts;
class ChatList;
class Link;
class Settings;

// Who can be written to, and the rules for beginning a conversation.
namespace contacts {

// Whether what was written, as `search::wanted` gives it, is found in a
// contact: in its name, its number or its address. A number is the same however
// it is written.
bool matches(const QJsonObject &contact, const QString &wanted);
// Those the daemon finds for a query that are not in the list yet: an address
// that was typed, or somebody whom a long list leaves out.
QList<QJsonObject> beyond(const QList<QJsonObject> &known, const QJsonArray &found);
// The accounts somebody can be written to from. One that is paused has nobody
// to ask for its contacts. `has`: the daemon knows contacts.
QList<QJsonObject> able(const QJsonArray &accounts, const QJsonObject &settings, bool has);
// What an account is called where several can be chosen from.
QString accountText(const QJsonObject &account);
// Whether a group can be made with what is filled in.
bool canCreate(const QString &name, qsizetype members);

// What is looked for, and how much of the answer is here.
struct Look {
    // As `search::wanted` gives it.
    QString wanted;
    // The ids of those the daemon finds for it. It may know somebody by another
    // name or number than what the list says.
    QSet<QString> found;
    // The whole list is on its way, or did not come.
    bool listing = false, unlisted = false;
    // What the daemon finds is on its way.
    bool asking = false;
    // Why the daemon cannot say who there is.
    QString trouble;
    // The first one is to be chosen as soon as there is one.
    bool entered = false;

    // Something else is looked for, whatever was found before.
    void turnTo(const QString &other);
    bool busy() const { return listing || asking; }
    // Whether somebody is shown. `listed` are those of the whole list; the
    // others are only there for what they were found for.
    bool shows(const QJsonObject &contact, bool listed) const;
    // Whether the first one is chosen now. `there`: there is one. One that may
    // still come is waited for.
    bool chooses(bool there);
};

} // namespace contacts

// The contacts of an account that match what is written, by their name.
class People : public QAbstractListModel
{
    Q_OBJECT
    Q_PROPERTY(QString query READ query WRITE setQuery NOTIFY queryChanged)
    // The daemon was asked, and did not answer yet.
    Q_PROPERTY(bool busy READ busy NOTIFY lookChanged)
    // Why it cannot say who there is, for when there is nobody to show.
    Q_PROPERTY(QString trouble READ trouble NOTIFY lookChanged)
    // [{contact, name}], those with a tick, in the order they got it.
    Q_PROPERTY(QVariantList chosen READ chosen NOTIFY chosenChanged)
public:
    enum Role { ContactRole = Qt::UserRole + 1, NameRole, DetailRole, AvatarRole, ChosenRole };

    explicit People(Link *link, QObject *parent = nullptr);

    QString query() const { return query_; }
    void setQuery(const QString &query);
    bool busy() const { return look_.busy(); }
    QString trouble() const { return look_.trouble; }
    QVariantList chosen() const;
    QStringList members() const;
    // What one of those with a tick is called.
    QString nameOf(const QString &contact) const;
    // Gives somebody a tick, or takes it off.
    Q_INVOKABLE void turn(const QString &contact);
    // Chooses the first one that is found for what is written, now or when the
    // daemon has found it.
    Q_INVOKABLE void enter();
    // Somebody else was chosen, or nobody is any more.
    void settle() { look_.entered = false; }
    // The first of them, or empty.
    QString first() const;

    // Those who are never shown, from the next `show` on, by their ids or by
    // what else they are known by.
    void leaveOut(const QSet<QString> &out) { out_ = out; }
    // Starts over with the contacts of an account; none without one.
    void show(const QString &account);
    QString account() const { return account_; }

    int rowCount(const QModelIndex &parent = {}) const override { return parent.isValid() ? 0 : int(shown_.size()); }
    QVariant data(const QModelIndex &index, int role) const override;
    QHash<int, QByteArray> roleNames() const override;

Q_SIGNALS:
    void queryChanged();
    void lookChanged();
    void chosenChanged();
    // By `enter`.
    void picked(const QString &contact);

private:
    struct Person {
        QJsonObject contact;
        // It is of the whole list, and not only of what a query found.
        bool listed;
    };
    // Asks for what is found for the query, or for the whole list.
    void ask(bool all);
    void add(const QJsonArray &answer, bool all);
    void chooseFirst();
    void sift();
    bool isChosen(const QString &contact) const;

    Link *link_;
    QString account_, query_;
    contacts::Look look_;
    QList<Person> people_;
    QList<QJsonObject> shown_, chosen_;
    QSet<QString> out_;
    // Goes up with every query and every account: late answers are dropped.
    int turn_ = 0, opened_ = 0;
};

// `NewChat` in QML: beginning a conversation with somebody, or a group.
class NewChat : public QObject
{
    Q_OBJECT
    // Whether there is an account for that.
    Q_PROPERTY(bool able READ able NOTIFY changed)
    // [{id, name}]
    Q_PROPERTY(QVariantList accounts READ accounts NOTIFY changed)
    Q_PROPERTY(QString account READ account WRITE setAccount NOTIFY accountChanged)
    // Whether that one makes groups.
    Q_PROPERTY(bool groups READ groups NOTIFY changed)
    // To choose one of, and to choose the members of a group from.
    Q_PROPERTY(People *people READ people CONSTANT)
    Q_PROPERTY(People *members READ members CONSTANT)
    Q_PROPERTY(QString name READ name WRITE setName NOTIFY changed)
    Q_PROPERTY(bool complete READ complete NOTIFY changed)
    // A conversation is on its way: one at a time.
    Q_PROPERTY(bool busy MEMBER busy_ NOTIFY changed)
    // Why a group could not be made.
    Q_PROPERTY(QString problem MEMBER problem_ NOTIFY changed)
public:
    // Without `settings` no account is paused.
    NewChat(Link *link, Accounts *accounts, ChatList *chats, Settings *settings = nullptr, QObject *parent = nullptr);

    bool able() const;
    QVariantList accounts() const;
    QString account() const { return people_.account(); }
    void setAccount(const QString &account);
    bool groups() const;
    People *people() { return &people_; }
    People *members() { return &members_; }
    QString name() const { return name_; }
    void setName(const QString &name);
    bool complete() const { return contacts::canCreate(name_, members_.members().size()); }

    // The sheet comes up, with an account of the tab that is on screen, and
    // goes.
    Q_INVOKABLE void open();
    Q_INVOKABLE void close();
    // Goes to the page of the group. What was filled in there stays for as
    // long as the account is the same.
    Q_INVOKABLE void openGroup();
    // Opens the conversation with somebody, which the daemon makes when there
    // is none.
    Q_INVOKABLE void begin(const QString &contact);
    Q_INVOKABLE void create();

Q_SIGNALS:
    void changed();
    void accountChanged();
    // The conversation is there, and to be shown.
    void begun(const QString &account, const QString &chat);
    void toast(const QString &text);

private:
    QList<QJsonObject> ables() const;
    void go(const QJsonObject &chat);

    Link *link_;
    Accounts *accounts_;
    ChatList *chats_;
    Settings *settings_;
    People people_, members_;
    QString name_, problem_;
    bool open_ = false, busy_ = false;
    // Which time it is open: what was asked for before is for nobody now.
    int turn_ = 0;
};
