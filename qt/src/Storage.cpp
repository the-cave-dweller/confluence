// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#include "Storage.h"

#include "Accounts.h"
#include "Explain.h"
#include "Link.h"
#include "Log.h"
#include "Media.h"
#include "OneFile.h"
#include "Texts.h"

#include <QJsonArray>
#include <algorithm>
#include <numeric>

namespace {

QList<QJsonObject> withFiles(const QJsonObject &usage, bool clearable)
{
    QList<QJsonObject> out;
    const QJsonArray items = usage["items"].toArray();
    for (const QJsonValue &item : items)
        if (item["clearable"].toBool() == clearable && item["files"].toInteger() > 0)
            out.append(item.toObject());
    return out;
}

// The name of a conversation in a list of them. An id has no line break.
QString nameOf(const QString &account, const QString &chat)
{
    return account + QLatin1Char('\n') + chat;
}

} // namespace

namespace usage {

QList<QJsonObject> clearable(const QJsonObject &usage)
{
    return withFiles(usage, true);
}

QList<QJsonObject> rows(const QJsonObject &usage)
{
    return withFiles(usage, true) + withFiles(usage, false);
}

QString taken(const QJsonObject &usage)
{
    const QJsonArray items = usage["items"].toArray();
    return media::sizeText(std::accumulate(items.begin(), items.end(), qint64(0), [](qint64 sum, const QJsonValue &item) { return sum + item["bytes"].toInteger(); }));
}

QString className(const QString &kind)
{
    if (kind == QLatin1String("images"))
        return text("Pictures");
    if (kind == QLatin1String("videos"))
        return text("Videos");
    if (kind == QLatin1String("voice"))
        return text("Voice messages and audio");
    if (kind == QLatin1String("files"))
        return text("Files");
    if (kind == QLatin1String("stickers"))
        return text("Stickers received");
    if (kind == QLatin1String("previews"))
        return text("Previews and avatars");
    if (kind == QLatin1String("library"))
        return text("Sticker library");
    if (kind == QLatin1String("history"))
        return text("Messages and accounts");
    return text("Other files");
}

QString classColor(const QString &kind)
{
    static const QHash<QString, QString> colors{{QStringLiteral("images"), QStringLiteral("#3584e4")}, {QStringLiteral("videos"), QStringLiteral("#9141ac")},
        {QStringLiteral("voice"), QStringLiteral("#2ec27e")}, {QStringLiteral("files"), QStringLiteral("#e66100")}, {QStringLiteral("stickers"), QStringLiteral("#e5a50a")}};
    return colors.value(kind, QStringLiteral("#77767b"));
}

QList<qreal> widths(const QList<qint64> &sizes, qreal width)
{
    constexpr qreal LEAST = 4;
    const qreal all = std::max<qint64>(1, std::accumulate(sizes.begin(), sizes.end(), qint64(0)));
    QList<qreal> out;
    for (const qint64 size : sizes)
        out.append(std::max(LEAST, qreal(size) / all * width));
    const qreal sum = std::max<qreal>(1, std::accumulate(out.begin(), out.end(), qreal(0)));
    for (qreal &part : out)
        part *= width / sum;
    return out;
}

QString freedText(qint64 freed)
{
    return freed <= 0 ? text("Nothing to clear") : textWith("Freed {}", media::sizeText(freed));
}

} // namespace usage

Storage::Storage(Link *link, Accounts *accounts, ChatList *chats, QObject *parent)
    : QObject(parent)
    , link_(link)
    , accounts_(accounts)
    , chats_(chats)
{
    connect(link, &Link::upChanged, this, [this](bool up) {
        if (!up)
            take({});
    });
    connect(link, &Link::greeted, this, [this] {
        if (watched_)
            ask();
    });
    connect(link, &Link::event, this, [this](const QJsonObject &event) {
        if (watched_ && event["event"].toString() == QLatin1String("media_removed"))
            ask();
    });
    // The names, and which of them keep their files.
    connect(chats, &ChatList::updated, this, [this](const QJsonObject &chat) {
        if (conversations_.contains(nameOf(chat["account"].toString(), chat["id"].toString())))
            Q_EMIT changed();
    });
    connect(accounts, &Accounts::changed, this, [this] {
        if (!conversations_.isEmpty())
            Q_EMIT changed();
    });
}

void Storage::setWatched(bool watched)
{
    if (watched == watched_)
        return;
    watched_ = watched;
    Q_EMIT watchedChanged();
    if (watched)
        ask();
}

// Many files leave at once: while the answer is on its way, one more question
// does for all of them.
void Storage::ask()
{
    if (!link_->has(QStringLiteral("storage")))
        return;
    if (asking_) {
        stale_ = true;
        return;
    }
    asking_ = true;
    link_->request({{"method", "storage_usage"}}, this, [this](const QJsonObject &reply, const QString &error) {
        asking_ = false;
        const bool again = std::exchange(stale_, false);
        if (error.isEmpty())
            take(reply["usage"].toObject());
        else
            qCWarning(LOG) << "[storage] asking what it takes:" << error;
        if (again && watched_)
            ask();
    });
}

void Storage::take(const QJsonObject &usage)
{
    if (usage.isEmpty())
        usage_.reset();
    else
        usage_ = usage;
    QStringList names;
    const QJsonArray chats = usage["chats"].toArray();
    for (const QJsonValue &chat : chats)
        names.append(nameOf(chat["account"].toString(), chat["chat"].toString()));
    const bool others = names != conversations_;
    conversations_ = names;
    // First what is said of each, then which there are.
    Q_EMIT changed();
    if (others)
        Q_EMIT conversationsChanged();
}

QVariantList Storage::items() const
{
    QVariantList out;
    const QList<QJsonObject> rows = usage_ ? usage::rows(*usage_) : QList<QJsonObject>();
    for (const QJsonObject &item : rows) {
        const QString kind = item["class"].toString();
        out.append(QVariantMap{{"id", kind}, {"title", usage::className(kind)}, {"color", usage::classColor(kind)}, {"files", textCount("1 file", "{} files", item["files"].toInteger())},
            {"size", media::sizeText(item["bytes"].toInteger())}, {"clearable", item["clearable"].toBool()}});
    }
    return out;
}

QList<qreal> Storage::widths(qreal width) const
{
    QList<qint64> sizes;
    const QList<QJsonObject> items = usage_ ? usage::clearable(*usage_) : QList<QJsonObject>();
    for (const QJsonObject &item : items)
        sizes.append(item["bytes"].toInteger());
    return usage::widths(sizes, width);
}

QString Storage::free() const
{
    const QJsonValue free = usage_ ? (*usage_)["free"] : QJsonValue();
    return free.isDouble() ? media::sizeText(free.toInteger()) : QString();
}

QVariantMap Storage::about() const
{
    QVariantMap out;
    const QJsonArray chats = usage_ ? (*usage_)["chats"].toArray() : QJsonArray();
    for (const QJsonValue &one : chats) {
        const ChatKey key = chats_->calledNow({one["account"].toString(), one["chat"].toString()});
        const QJsonObject chat = chats_->find(key);
        // One that is not in the list goes by what the network calls it.
        const QString name = chat["name"].toString();
        out.insert(nameOf(key.first, key.second),
            QVariantMap{{"account", key.first}, {"chat", key.second}, {"name", name.isEmpty() ? key.second : name}, {"avatar", chat["avatar"].toString()},
                {"files", textCount("1 file", "{} files", one["files"].toInteger())}, {"size", media::sizeText(one["bytes"].toInteger())}, {"keep", chat["keep_media"].toBool()},
                {"busy", emptying_.contains(key)},
                // The list of its files is another matter for the daemon. A
                // paused account has its files here all the same.
                {"removable", link_->has(QStringLiteral("search")) && !accounts_->find(key.first).isEmpty()}});
    }
    return out;
}

void Storage::clear(const QStringList &kinds, int days)
{
    const QJsonObject request{{"method", "clear_storage"}, {"classes", QJsonArray::fromStringList(kinds)}, {"older_than_days", days}, {"account", QJsonValue::Null}};
    link_->request(request, this, [this](const QJsonObject &reply, const QString &error) {
        Q_EMIT toast(error.isEmpty() ? usage::freedText(reply["freed"].toInteger()) : explain(error, "Could not free the space"));
        if (error.isEmpty())
            take(reply["usage"].toObject());
    });
}

void Storage::keep(const QString &account, const QString &chat, bool on)
{
    const QJsonObject request{{"method", "set_chat_keep_media"}, {"account", account}, {"chat", chat}, {"keep", on}};
    link_->request(request, this, [this](const QJsonObject &, const QString &error) {
        if (!error.isEmpty())
            Q_EMIT toast(explain(error, "Could not change the chat"));
    });
}

qint64 Storage::takenBy(const ChatKey &key) const
{
    const QJsonArray chats = usage_ ? (*usage_)["chats"].toArray() : QJsonArray();
    for (const QJsonValue &chat : chats)
        if (chats_->calledNow({chat["account"].toString(), chat["chat"].toString()}) == chats_->calledNow(key))
            return chat["bytes"].toInteger();
    return 0;
}

// There is no request for all of them at once.
void Storage::empty(const QString &account, const QString &chat)
{
    const ChatKey key(account, chat);
    if (emptying_.contains(key))
        return;
    emptying_[key].before = takenBy(key);
    Q_EMIT changed();
    readOn(key);
}

void Storage::readOn(const ChatKey &key)
{
    const std::optional<Back::From> from = emptying_[key].back.ask();
    if (!from) {
        emptied(key);
        return;
    }
    const QJsonObject request{{"method", "list_media"}, {"account", key.first}, {"chat", chats_->calledNow(key).second}, {"kinds", QJsonArray()},
        {"before", from->before ? QJsonValue(*from->before) : QJsonValue()}, {"before_id", from->id.isEmpty() ? QJsonValue() : QJsonValue(from->id)}, {"limit", Back::MEDIA}};
    link_->request(request, this, [this, key](const QJsonObject &reply, const QString &error) {
        Emptying &now = emptying_[key];
        if (!error.isEmpty()) {
            now.refused = error;
            emptied(key);
            return;
        }
        const QJsonArray messages = reply["messages"].toArray();
        std::optional<Back::From> last;
        if (!messages.isEmpty())
            last = Back::From{messages.last()["ts"].toInteger(), messages.last()["id"].toString()};
        now.back.took(last, reply["more"].toBool());
        for (const QJsonValue &message : messages)
            if (onefile::isOurs(message["content"]["path"].toString()))
                now.messages.append(message["id"].toString());
        dropNext(key);
    });
}

void Storage::dropNext(const ChatKey &key)
{
    Emptying &now = emptying_[key];
    if (now.messages.isEmpty()) {
        readOn(key);
        return;
    }
    link_->request({{"method", "drop_media"}, {"account", key.first}, {"chat", chats_->calledNow(key).second}, {"message", now.messages.takeFirst()}}, this, [this, key](const QJsonObject &, const QString &error) {
        // One still to be sent needs its file, for one.
        if (!error.isEmpty()) {
            qCInfo(LOG) << "[storage] a file stays:" << error;
            emptying_[key].refused = error;
        }
        dropNext(key);
    });
}

void Storage::emptied(const ChatKey &key)
{
    link_->request({{"method", "storage_usage"}}, this, [this, key](const QJsonObject &reply, const QString &error) {
        const Emptying done = emptying_.take(key);
        if (!error.isEmpty()) {
            Q_EMIT toast(explain(error, "Could not load the list"));
            Q_EMIT changed();
            return;
        }
        take(reply["usage"].toObject());
        const qint64 freed = done.before - takenBy(key);
        Q_EMIT toast(freed <= 0 && !done.refused.isEmpty() ? explain(done.refused, "Could not delete the file") : usage::freedText(freed));
    });
}
