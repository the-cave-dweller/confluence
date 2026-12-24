// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#pragma once
#include "Paths.h"

#include <QFileInfo>
#include <QJsonArray>
#include <QJsonDocument>
#include <QJsonObject>
#include <QLocalServer>
#include <QLocalSocket>
#include <QPointer>
#include <functional>

// The other end of `Link` for a test, within the same process: it listens
// where the daemon would in the test's own folder, notes what is asked and
// answers what the test says.
class Peer : public QObject
{
    Q_OBJECT
public:
    Peer()
    {
        connect(&server_, &QLocalServer::newConnection, this, [this] {
            client_ = server_.nextPendingConnection();
            connect(client_, &QLocalSocket::readyRead, this, [this, client = client_] {
                while (client->canReadLine())
                    take(QJsonDocument::fromJson(client->readLine()).object());
            });
        });
        listen();
    }

    void listen()
    {
        QDir().mkpath(QFileInfo(paths::socketPath()).path());
        QLocalServer::removeServer(paths::socketPath());
        if (!server_.listen(paths::socketPath()))
            qFatal("the test cannot listen at %s", qPrintable(paths::socketPath()));
    }

    // The reply to a request, by its method. An empty one leaves it waiting.
    std::function<QJsonObject(const QString &method, const QJsonObject &request)> answer;
    QJsonObject hello{{"reply", "hello"}, {"version", 1}, {"daemon", "0.2.0"}, {"features", QJsonArray{"transfers", "settings", "storage"}}};

    // What it answers to `list_transfers` and `get_settings`.
    QJsonArray transfers;
    QJsonObject settings{{"reply", "settings"}, {"settings", QJsonObject{}}, {"status", QJsonObject{}}};

    // Every request so far, or those of one method.
    QList<QJsonObject> asked(const QString &method) const
    {
        QList<QJsonObject> out;
        for (const QJsonObject &frame : frames_)
            if (frame["body"]["method"].toString() == method)
                out.append(frame["body"].toObject());
        return out;
    }
    // The id of the last request of a method.
    qint64 idOf(const QString &method) const
    {
        for (auto frame = frames_.crbegin(); frame != frames_.crend(); ++frame)
            if ((*frame)["body"]["method"].toString() == method)
                return (*frame)["id"].toInteger();
        return -1;
    }
    void forget() { frames_.clear(); }

    void reply(qint64 id, const QJsonObject &body) { write({{"t", "res"}, {"id", id}, {"body", body}}); }
    void say(const QJsonObject &event) { write({{"t", "ev"}, {"body", event}}); }
    void write(const QJsonObject &frame) { write(QJsonDocument(frame).toJson(QJsonDocument::Compact)); }
    void write(const QByteArray &line)
    {
        client_->write(line + '\n');
        client_->flush();
    }
    // The daemon ends, and the next one is there at once.
    void drop() { client_->abort(); }
    // The daemon ends.
    void leave()
    {
        server_.close();
        client_->abort();
    }

private:
    void take(const QJsonObject &frame)
    {
        frames_.append(frame);
        const QJsonObject request = frame["body"].toObject();
        const QString method = request["method"].toString();
        const QJsonObject body = method == QLatin1String("hello") ? hello
            : method == QLatin1String("list_transfers") ? QJsonObject{{"reply", "transfers"}, {"transfers", transfers}}
            : method == QLatin1String("get_settings") ? settings
            : answer ? answer(method, request) : QJsonObject{{"reply", "ok"}};
        if (!body.isEmpty())
            reply(frame["id"].toInteger(), body);
    }

    QLocalServer server_;
    QPointer<QLocalSocket> client_;
    QList<QJsonObject> frames_;
};
