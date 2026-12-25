// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#include "NewChat.h"

#include "Accounts.h"
#include "ChatList.h"
#include "Fold.h"
#include "Link.h"
#include "Log.h"
#include "Networks.h"
#include "Pages.h"
#include "Settings.h"
#include "Texts.h"

#include <algorithm>
#include <utility>

namespace {

// The digits of a text that is a number, or a part of one, however it is
// written; empty for any other.
QString digitsOf(const QString &text)
{
    static const QString between = QStringLiteral("+-./()");
    const auto isDigit = [](QChar c) { return c >= QLatin1Char('0') && c <= QLatin1Char('9'); };
    QString out;
    for (const QChar c : text) {
        if (isDigit(c))
            out += c;
        else if (!c.isSpace() && !between.contains(c))
            return {};
    }
    // Fewer are in too many numbers.
    return out.size() >= 3 ? out : QString();
}

} // namespace

bool contacts::matches(const QJsonObject &contact, const QString &wanted)
{
    const QString number = digitsOf(wanted);
    const auto has = [&](const QString &text) { return search::fold(text).contains(wanted) || (!number.isEmpty() && digitsOf(text).contains(number)); };
    return has(contact["name"].toString()) || has(contact["detail"].toString());
}

void contacts::Look::turnTo(const QString &other)
{
    Look next;
    next.wanted = other;
    next.listing = listing;
    next.unlisted = unlisted;
    *this = next;
}

bool contacts::Look::shows(const QJsonObject &contact, bool listed) const
{
    return found.contains(contact["id"].toString()) || (listed && matches(contact, wanted));
}

bool contacts::Look::chooses(bool there)
{
    // With nothing written the first one is nobody in particular.
    const bool meant = entered && !wanted.isEmpty();
    entered = meant && !there && busy();
    return meant && there;
}

QList<QJsonObject> contacts::beyond(const QList<QJsonObject> &known, const QJsonArray &found)
{
    QList<QJsonObject> out;
    for (const QJsonValue &one : found)
        if (std::none_of(known.begin(), known.end(), [&one](const QJsonObject &other) { return other["id"] == one["id"]; }))
            out.append(one.toObject());
    return out;
}

QList<QJsonObject> contacts::able(const QJsonArray &accounts, const QJsonObject &settings, bool has)
{
    QList<QJsonObject> out;
    for (const QJsonValue &account : accounts)
        if (has && account["features"]["contacts"].toBool() && pages::connects(account["id"].toString(), settings))
            out.append(account.toObject());
    return out;
}

QString contacts::accountText(const QJsonObject &account)
{
    return QStringLiteral("%1 · %2").arg(networks::accountName(account), account["label"].toString());
}

bool contacts::canCreate(const QString &name, qsizetype members)
{
    return !name.trimmed().isEmpty() && members > 0;
}

People::People(Link *link, QObject *parent)
    : QAbstractListModel(parent)
    , link_(link)
{
}

void People::show(const QString &account)
{
    account_ = account;
    ++turn_;
    ++opened_;
    beginResetModel();
    people_.clear();
    shown_.clear();
    endResetModel();
    chosen_.clear();
    look_ = {};
    look_.wanted = search::wanted(query_);
    Q_EMIT chosenChanged();
    Q_EMIT lookChanged();
    if (account_.isEmpty())
        return;
    ask(true);
    if (!look_.wanted.isEmpty())
        ask(false);
}

void People::setQuery(const QString &query)
{
    if (query == query_)
        return;
    query_ = query;
    const QString wanted = search::wanted(query);
    const bool other = wanted != look_.wanted;
    if (other)
        look_.turnTo(wanted);
    Q_EMIT queryChanged();
    if (account_.isEmpty() || !other)
        return;
    // What was asked for before it is dropped, also when nothing is asked now.
    ++turn_;
    sift();
    Q_EMIT lookChanged();
    if (!wanted.isEmpty())
        ask(false);
    else if (look_.unlisted)
        ask(true);
}

void People::ask(bool all)
{
    if (all) {
        look_.listing = true;
        look_.unlisted = false;
    } else {
        look_.asking = true;
    }
    Q_EMIT lookChanged();
    const QJsonObject request{{"method", "list_contacts"}, {"account", account_}, {"query", all ? QJsonValue() : QJsonValue(query_.trimmed())}};
    link_->request(request, this, [this, all, turn = turn_, opened = opened_](const QJsonObject &answer, const QString &error) {
        // The whole list counts however late it comes.
        if (opened != opened_ || (!all && turn != turn_))
            return;
        if (all) {
            look_.listing = false;
            look_.unlisted = !error.isEmpty();
        } else {
            look_.asking = false;
        }
        // No note that goes by itself: each letter would bring one more.
        look_.trouble = error.isEmpty() ? QString() : daemonText(error);
        if (error.isEmpty())
            add(answer["contacts"].toArray(), all);
        else
            qCWarning(LOG) << "[new chat] asking for the contacts failed:" << error;
        Q_EMIT lookChanged();
        chooseFirst();
    });
}

void People::enter()
{
    look_.entered = true;
    chooseFirst();
}

void People::chooseFirst()
{
    if (look_.chooses(!shown_.isEmpty()))
        Q_EMIT picked(first());
}

void People::add(const QJsonArray &answer, bool all)
{
    QJsonArray told;
    for (const QJsonValue &one : answer)
        if (const QString detail = one["detail"].toString(); !out_.contains(one["id"].toString()) && (detail.isEmpty() || !out_.contains(detail)))
            told.append(one);
    QSet<QString> ids;
    for (const QJsonValue &one : told)
        ids.insert(one["id"].toString());
    if (!all)
        look_.found = ids;
    // What was found for an earlier query has had its time, and so has what the
    // whole list brings again.
    people_.removeIf([&](const Person &one) { return !one.listed && (!all || ids.contains(one.contact["id"].toString())); });
    QList<QJsonObject> known;
    for (const Person &one : std::as_const(people_))
        known.append(one.contact);
    const QList<QJsonObject> added = contacts::beyond(known, told);
    for (const QJsonObject &contact : added)
        people_.append({contact, all});
    sift();
}

// Works out who is shown.
void People::sift()
{
    QList<std::pair<QString, QJsonObject>> found;
    for (const Person &one : std::as_const(people_))
        if (look_.shows(one.contact, one.listed))
            found.append({search::fold(one.contact["name"].toString()), one.contact});
    std::stable_sort(found.begin(), found.end(), [](const auto &a, const auto &b) { return a.first < b.first; });
    beginResetModel();
    shown_.clear();
    for (const auto &[name, contact] : std::as_const(found))
        shown_.append(contact);
    endResetModel();
}

bool People::isChosen(const QString &contact) const
{
    return std::any_of(chosen_.begin(), chosen_.end(), [&contact](const QJsonObject &one) { return one["id"].toString() == contact; });
}

void People::turn(const QString &contact)
{
    settle();
    if (!chosen_.removeIf([&contact](const QJsonObject &one) { return one["id"].toString() == contact; })) {
        const auto one = std::find_if(shown_.begin(), shown_.end(), [&contact](const QJsonObject &other) { return other["id"].toString() == contact; });
        if (one == shown_.end())
            return;
        chosen_.append(*one);
    }
    for (int row = 0; row < shown_.size(); ++row)
        if (shown_[row]["id"].toString() == contact)
            Q_EMIT dataChanged(index(row), index(row), {ChosenRole});
    Q_EMIT chosenChanged();
}

QVariantList People::chosen() const
{
    QVariantList out;
    for (const QJsonObject &one : chosen_)
        out.append(QVariantMap{{"contact", one["id"].toString()}, {"name", one["name"].toString()}});
    return out;
}

QStringList People::members() const
{
    QStringList out;
    for (const QJsonObject &one : chosen_)
        out.append(one["id"].toString());
    return out;
}

QString People::nameOf(const QString &contact) const
{
    const auto one = std::find_if(chosen_.begin(), chosen_.end(), [&contact](const QJsonObject &other) { return other["id"].toString() == contact; });
    return one == chosen_.end() ? QString() : (*one)["name"].toString();
}

QString People::first() const
{
    return shown_.isEmpty() ? QString() : shown_.first()["id"].toString();
}

QVariant People::data(const QModelIndex &index, int role) const
{
    if (!checkIndex(index, CheckIndexOption::IndexIsValid))
        return {};
    const QJsonObject &contact = shown_[index.row()];
    switch (role) {
    case ContactRole:
        return contact["id"].toString();
    case NameRole:
        return contact["name"].toString();
    case DetailRole:
        // Somebody without a name is called by it already.
        return contact["detail"] == contact["name"] ? QString() : contact["detail"].toString();
    case AvatarRole:
        return contact["avatar"].toString();
    case ChosenRole:
        return isChosen(contact["id"].toString());
    }
    return {};
}

QHash<int, QByteArray> People::roleNames() const
{
    return {{ContactRole, "contact"}, {NameRole, "name"}, {DetailRole, "detail"}, {AvatarRole, "avatar"}, {ChosenRole, "chosen"}};
}

NewChat::NewChat(Link *link, Accounts *accounts, ChatList *chats, Settings *settings, QObject *parent)
    : QObject(parent)
    , link_(link)
    , accounts_(accounts)
    , chats_(chats)
    , settings_(settings)
    , people_(link)
    , members_(link)
{
    connect(accounts, &Accounts::changed, this, &NewChat::changed);
    connect(link, &Link::greeted, this, &NewChat::changed);
    connect(link, &Link::upChanged, this, &NewChat::changed);
    // No conversation begins from an account that is paused.
    if (settings)
        connect(settings, &Settings::changed, this, &NewChat::changed);
    connect(&members_, &People::chosenChanged, this, [this] {
        problem_.clear();
        Q_EMIT changed();
    });
}

QList<QJsonObject> NewChat::ables() const
{
    return contacts::able(accounts_->raw(), settings_ ? settings_->raw() : QJsonObject(), link_->has(QStringLiteral("contacts")));
}

bool NewChat::able() const
{
    return !ables().isEmpty();
}

QVariantList NewChat::accounts() const
{
    QVariantList out;
    for (const QJsonObject &account : ables())
        out.append(QVariantMap{{"id", account["id"].toString()}, {"name", contacts::accountText(account)}});
    return out;
}

bool NewChat::groups() const
{
    return accounts_->find(account()).value(QStringLiteral("features"))["new_group"].toBool();
}

void NewChat::open()
{
    const QList<QJsonObject> able = ables();
    if (able.isEmpty())
        return;
    open_ = true;
    ++turn_;
    busy_ = false;
    const QStringList tab = chats_->accountsOfTab();
    const auto start = std::find_if(tab.begin(), tab.end(), [&able](const QString &id) {
        return std::any_of(able.begin(), able.end(), [&id](const QJsonObject &account) { return account["id"].toString() == id; });
    });
    people_.setQuery({});
    members_.show({});
    setAccount(start != tab.end() ? *start : able.first()["id"].toString());
}

void NewChat::close()
{
    open_ = false;
    ++turn_;
    busy_ = false;
    for (People *one : {&people_, &members_}) {
        one->show({});
        one->setQuery({});
    }
    name_.clear();
    problem_.clear();
    Q_EMIT changed();
    Q_EMIT accountChanged();
}

void NewChat::setAccount(const QString &account)
{
    if (account == people_.account())
        return;
    people_.show(account);
    Q_EMIT accountChanged();
    Q_EMIT changed();
}

void NewChat::setName(const QString &name)
{
    if (name == name_)
        return;
    name_ = name;
    problem_.clear();
    Q_EMIT changed();
}

void NewChat::openGroup()
{
    if (members_.account() == account())
        return;
    members_.setQuery({});
    members_.show(account());
    setName({});
}

void NewChat::begin(const QString &contact)
{
    if (busy_ || !open_ || contact.isEmpty())
        return;
    people_.settle();
    busy_ = true;
    Q_EMIT changed();
    link_->request({{"method", "start_chat"}, {"account", account()}, {"contact", contact}}, this, [this, turn = turn_](const QJsonObject &answer, const QString &error) {
        // Closed meanwhile: the user has gone somewhere else.
        if (turn != turn_)
            return;
        busy_ = false;
        Q_EMIT changed();
        if (error.isEmpty()) {
            go(answer["chat"].toObject());
            return;
        }
        qCWarning(LOG) << "[new chat] beginning a conversation failed:" << error;
        Q_EMIT toast(daemonText(error));
    });
}

void NewChat::create()
{
    if (busy_ || !open_ || !complete())
        return;
    busy_ = true;
    problem_.clear();
    Q_EMIT changed();
    const QJsonObject request{{"method", "create_group"}, {"account", members_.account()}, {"name", name_.trimmed()}, {"members", QJsonArray::fromStringList(members_.members())}};
    link_->request(request, this, [this, turn = turn_](const QJsonObject &answer, const QString &error) {
        if (turn != turn_)
            return;
        busy_ = false;
        // It stays with what is filled in, to be read and tried again.
        if (!error.isEmpty()) {
            qCWarning(LOG) << "[new chat] making a group failed:" << error;
            problem_ = daemonText(error);
        }
        Q_EMIT changed();
        if (error.isEmpty())
            go(answer["chat"].toObject());
    });
}

void NewChat::go(const QJsonObject &chat)
{
    chats_->admit(chat);
    Q_EMIT begun(chat["account"].toString(), chat["id"].toString());
}
