// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#include "Link.h"

#include "Log.h"
#include "Paths.h"

#include <QJsonArray>
#include <QJsonDocument>
#include <QRegularExpression>
#include <QSet>

namespace {

// The version of the protocol this program speaks, `PROTOCOL_VERSION` in
// `confluence_core::ipc`.
constexpr int PROTOCOL = 1;

// The optional parts of the protocol whose replies and events this program
// reads, by their names in `confluence_core::ipc::feature`.
const QStringList UNDERSTOOD{QStringLiteral("transfers"), QStringLiteral("settings"), QStringLiteral("storage"), QStringLiteral("played"),
    QStringLiteral("resend"), QStringLiteral("edit"), QStringLiteral("forward"), QStringLiteral("search"), QStringLiteral("recording"),
    QStringLiteral("replaces"), QStringLiteral("switches"), QStringLiteral("mute"), QStringLiteral("chats"), QStringLiteral("contacts"),
    QStringLiteral("identity"), QStringLiteral("details"), QStringLiteral("link_previews"), QStringLiteral("packs"), QStringLiteral("whatsapp_mode"), QStringLiteral("pack_aliases")};

// The kind of reply of every request whose reply is read. One of another kind
// would pass for an empty list or a zero.
const QHash<QString, QString> &answers()
{
    static const QHash<QString, QString> all{
        {"list_accounts", "accounts"},
        {"list_chats", "chats"},
        {"list_calls", "calls"},
        {"get_messages", "messages"},
        {"load_older", "messages"},
        {"search_messages", "messages"},
        {"list_media", "messages"},
        {"login", "flow"},
        {"telegram_api", "flag"},
        {"list_stickers", "stickers"},
        {"import_stickers", "imported"},
        {"export_stickers", "imported"},
        {"sticker_sync_status", "sticker_sync"},
        {"set_sticker_sync", "sticker_sync"},
        {"undo_sticker_sync", "sticker_sync"},
        {"list_sticker_packs", "sticker_packs"},
        {"set_pack_network", "sticker_packs"},
        {"edit_sticker_folder", "sticker_packs"},
        {"list_transfers", "transfers"},
        {"get_settings", "settings"},
        {"set_settings", "settings"},
        {"storage_usage", "storage"},
        {"clear_storage", "storage"},
        {"list_contacts", "contacts"},
        {"start_chat", "chat"},
        {"create_group", "chat"},
        {"chat_details", "chat_details"},
        {"administer", "admin"},
        {"link_preview", "link_preview"},
    };
    return all;
}

// Whether this program knows a kind of reply at all.
bool known(const QString &kind)
{
    static const QSet<QString> all = [] {
        QSet<QString> out{"ok", "hello", "sent", "call"};
        for (const QString &one : answers())
            out.insert(one);
        return out;
    }();
    return all.contains(kind);
}

// The id in a line that is not JSON as a whole; -1 without one.
qint64 idIn(const QByteArray &line)
{
    static const QRegularExpression id(QStringLiteral("^\\s*\\{\\s*\"t\"\\s*:\\s*\"res\"\\s*,\\s*\"id\"\\s*:\\s*(\\d+)"));
    const QRegularExpressionMatch match = id.match(QString::fromUtf8(line.left(80)));
    return match.hasMatch() ? match.captured(1).toLongLong() : -1;
}

} // namespace

Link::Link(QObject *parent)
    : QObject(parent)
{
    limit_.setSingleShot(true);
    connect(&limit_, &QTimer::timeout, this, [this] {
        Q_EMIT overdue();
        release();
    });
    retry_.setSingleShot(true);
    connect(&retry_, &QTimer::timeout, this, &Link::connectNow);
    patience_.setSingleShot(true);
    connect(&patience_, &QTimer::timeout, this, &Link::giveUp);
    connect(&socket_, &QLocalSocket::connected, this, [this] {
        attempts_ = 0;
        starter_.end();
        greet();
        Q_EMIT upChanged(true);
    });
    connect(&socket_, &QLocalSocket::readyRead, this, &Link::read);
    connect(&socket_, &QLocalSocket::disconnected, this, [this] {
        // What is kept back is older than the lists of the next connection.
        limit_.stop();
        held_.clear();
        holding_ = foreign_ = false;
        features_.reset();
        failAll(QStringLiteral("the background service went away"));
        if (late_)
            giveUp();
        else if (!patience_.isActive())
            expect();
        Q_EMIT upChanged(false);
        retry_.start(1000);
    });
    connect(&socket_, &QLocalSocket::errorOccurred, this, [this](QLocalSocket::LocalSocketError error) {
        if (error == QLocalSocket::PeerClosedError || socket_.state() == QLocalSocket::ConnectedState)
            return;
        if (attempts_++ == 0 && !keep_)
            starter_.begin();
        // Quick while the daemon starts, then at ease.
        retry_.start(attempts_ < 20 ? 300 : 3000);
    });
}

void Link::start()
{
    expect();
    connectNow();
}

void Link::expect()
{
    late_ = false;
    patience_.start(awayMs);
}

void Link::giveUp()
{
    late_ = true;
    // One that took the connection may still be opening its store.
    if (up())
        return;
    qCWarning(LOG) << "[link] nobody answers as the daemon";
    setAway(true);
}

void Link::served()
{
    patience_.stop();
    late_ = false;
}

void Link::setAway(bool away)
{
    if (away == away_)
        return;
    away_ = away;
    Q_EMIT awayChanged();
}

void Link::tryAgain()
{
    if (!away_)
        return;
    qCInfo(LOG) << "[link] looking for the daemon once more";
    attempts_ = 0;
    expect();
    setAway(false);
    connectNow();
}

void Link::replace()
{
    replaced_ = true;
    served();
    send({{"method", "quit"}});
}

void Link::connectNow()
{
    if (socket_.state() == QLocalSocket::UnconnectedState)
        socket_.connectToServer(paths::socketPath());
}

void Link::request(const QJsonObject &body, QObject *context, Done done)
{
    if (!up()) {
        done({}, QStringLiteral("not connected to the background service"));
        return;
    }
    const qint64 id = next_++;
    waiting_.insert(id, {context, std::move(done), answers().value(body["method"].toString())});
    const QJsonObject frame{{"t", "req"}, {"id", id}, {"body", body}};
    socket_.write(QJsonDocument(frame).toJson(QJsonDocument::Compact) + '\n');
}

void Link::send(const QJsonObject &body)
{
    request(body, this, [method = body["method"].toString()](const QJsonObject &, const QString &error) {
        if (!error.isEmpty())
            qCWarning(LOG) << "[link]" << method << "failed:" << error;
    });
}

void Link::greet()
{
    request({{"method", "hello"}, {"understands", QJsonArray::fromStringList(UNDERSTOOD)}}, this, [this](const QJsonObject &reply, const QString &error) {
        if (!error.isEmpty()) {
            qCWarning(LOG) << "[link] asking the daemon for its version:" << error;
            return;
        }
        features_ = reply["features"].toVariant().toStringList();
        if (const int version = reply["version"].toInt(); version != PROTOCOL)
            qCCritical(LOG) << "[link] the daemon" << reply["daemon"].toString() << "speaks protocol" << version << "and this program protocol" << PROTOCOL;
        if (judge(reply, 0, !keep_ && !replaced_) != Standing::Replace) {
            settle(reply, std::nullopt);
            return;
        }
        request({{"method", "list_calls"}}, this, [this, reply](const QJsonObject &answer, const QString &error) {
            settle(reply, error.isEmpty() ? std::optional(answer["calls"].toArray().size()) : std::nullopt);
        });
    });
}

Link::Standing Link::judge(const QJsonObject &hello, std::optional<qsizetype> calls, bool mayReplace)
{
    const bool complete = hello["version"].toInt() == PROTOCOL && hello["features"].toArray().contains(QStringLiteral("transfers"));
    const bool same = hello["daemon"].toString() == QStringLiteral(CONFLUENCE_VERSION);
    if (complete && same)
        return Standing::Fits;
    if (mayReplace && calls == 0)
        return Standing::Replace;
    return complete ? Standing::Fits : Standing::Unfit;
}

void Link::settle(const QJsonObject &hello, std::optional<qsizetype> calls)
{
    // The connection can be over by the time the calls are known.
    if (!up())
        return;
    const Standing standing = judge(hello, calls, !keep_ && !replaced_);
    if (standing == Standing::Replace) {
        qCInfo(LOG) << "[link] the daemon is" << hello["daemon"].toString() << "and this program" << CONFLUENCE_VERSION << ": replacing it";
        replace();
        return;
    }
    foreign_ = standing == Standing::Unfit;
    if (foreign_)
        qCWarning(LOG) << "[link] the daemon is of another version and stays";
    Q_EMIT greeted();
}

void Link::hold()
{
    held_.clear();
    holding_ = true;
    limit_.start(holdMs);
}

void Link::release()
{
    served();
    limit_.stop();
    holding_ = false;
    const auto held = std::exchange(held_, {});
    for (const QJsonObject &body : held)
        Q_EMIT event(body);
}

void Link::read()
{
    while (socket_.canReadLine()) {
        const QByteArray line = socket_.readLine();
        // Only now: one that cannot start may take the connection, too.
        setAway(false);
        QJsonParseError problem;
        const QJsonObject frame = QJsonDocument::fromJson(line, &problem).object();
        if (problem.error != QJsonParseError::NoError) {
            qCWarning(LOG) << "[link] bad frame from the daemon:" << problem.errorString();
            finish(idIn(line), {}, problem.errorString());
        } else if (frame["t"].toString() != QLatin1String("ev")) {
            finish(frame["id"].toInteger(-1), frame["body"].toObject(), {});
        } else if (holding_) {
            held_.append(frame["body"].toObject());
        } else {
            Q_EMIT event(frame["body"].toObject());
        }
    }
}

// Ends the request `id` with its reply. One that cannot be read, from a newer
// daemon, is still the only answer the request will get.
void Link::finish(qint64 id, const QJsonObject &reply, const QString &problem)
{
    const QString kind = reply["reply"].toString(), message = reply["message"].toString();
    const bool error = kind == QLatin1String("error") && !message.isEmpty();
    if (id == 0 && error) {
        // The daemon could not read a request, not even its id. One of those
        // waiting will get no other answer and there is no telling which.
        qCWarning(LOG) << "[link] the daemon could not read a request";
        failAll(message);
        return;
    }
    const Waiter waiter = waiting_.take(id);
    if (!waiter.context)
        return;
    if (error) {
        waiter.done({}, message);
    } else if (known(kind) && (waiter.kind.isEmpty() || waiter.kind == kind)) {
        waiter.done(reply, {});
    } else {
        qCWarning(LOG) << "[link] a reply that is not understood:" << kind;
        waiter.done({}, QStringLiteral("the background service gave an answer that is not understood: ") + (problem.isEmpty() ? kind : problem));
    }
}

void Link::failAll(const QString &error)
{
    const auto waiting = std::exchange(waiting_, {});
    for (const Waiter &waiter : waiting)
        if (waiter.context)
            waiter.done({}, error);
}
