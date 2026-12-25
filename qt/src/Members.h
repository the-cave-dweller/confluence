// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#pragma once
#include <QAbstractListModel>
#include <QJsonArray>
#include <QJsonObject>
#include <QList>
#include <QSet>
#include <QString>
#include <functional>
#include <optional>

// Who is in a group, and what can be done with each of them.
namespace members {

// From so many on there is a field to look for one.
constexpr int MANY = 20;

enum class Act {
    // Write to them alone.
    Message,
    MakeAdmin,
    NoAdmin,
    Remove,
};
// The name of an act in QML, what it says and its icon.
QString name(Act act);
QString label(Act act);
QString icon(Act act);

// What somebody is in a group. An older daemon only says who is an admin.
QString role(const QJsonObject &member);
// What to say of them beside their name; empty for most.
QString mark(const QJsonObject &member);
// What can be done with a member, in the order of the menu: nothing with
// oneself, nor with the owner. `has`: whether the daemon has a feature.
QList<Act> acts(const QJsonObject &account, const QJsonObject &chat, const QJsonObject &member, const std::function<bool(const QString &)> &has);

// How many there are in all, where only some of them are listed: `here` is how
// many, and `count` what the network says, zero when it does not. A list that
// nobody gives is not one that is cut short.
std::optional<qint64> partly(qint64 here, qint64 count);
// Whether what was written, as `search::wanted` gives it, is found in a member.
bool matches(const QJsonObject &member, const QString &wanted);

} // namespace members

// The members of the group on screen, as far as they are found by what is
// written in the field over them.
class MemberList : public QAbstractListModel
{
    Q_OBJECT
    Q_PROPERTY(QString query READ query WRITE setQuery NOTIFY queryChanged)
    // Whether there is such a field, and whether nobody is found.
    Q_PROPERTY(bool many READ many NOTIFY changed)
    Q_PROPERTY(bool nothing READ nothing NOTIFY changed)
public:
    enum Role {
        MemberRole = Qt::UserRole + 1,
        // As it is shown, and what the letters in the place of a picture are
        // taken from.
        NameRole, FaceRole, DetailRole, AvatarRole, MarkRole,
        // Whether there is something to do with them, and whether something is
        // being done.
        AbleRole, BusyRole,
    };

    explicit MemberList(QObject *parent = nullptr) : QAbstractListModel(parent) {}

    QString query() const { return query_; }
    void setQuery(const QString &query);
    bool many() const { return all_.size() >= members::MANY; }
    bool nothing() const { return !query_.isEmpty() && shown_.isEmpty(); }
    qsizetype size() const { return all_.size(); }
    QJsonObject find(const QString &member) const;

    // Those there are by now, each once. The rows of those that were there
    // stay. `able`: whether there is something to do with one.
    void show(const QJsonArray &members, const std::function<bool(const QJsonObject &)> &able);
    // Another group: nobody of the one before.
    void clear();
    void setBusy(const QString &member, bool busy);
    bool isBusy(const QString &member) const { return busy_.contains(member); }

    int rowCount(const QModelIndex &parent = {}) const override { return parent.isValid() ? 0 : int(shown_.size()); }
    QVariant data(const QModelIndex &index, int role) const override;
    QHash<int, QByteArray> roleNames() const override;

Q_SIGNALS:
    void queryChanged();
    void changed();

private:
    struct Row {
        QJsonObject member;
        bool able = false;
        QString id() const { return member["id"].toString(); }
        bool operator==(const Row &) const = default;
    };
    // Makes the rows those that are found.
    void settle();

    QList<Row> all_, shown_;
    QSet<QString> busy_;
    QString query_;
};
