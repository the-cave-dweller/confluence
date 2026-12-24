// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#include "Link.h"

#include "Log.h"
#include "Paths.h"
#include "Texts.h"

#include <QCoreApplication>
#include <QFileInfo>
#include <QJsonDocument>
#include <QProcess>

Link::Link(QObject *parent)
    : QObject(parent)
{
    retry_.setSingleShot(true);
    connect(&retry_, &QTimer::timeout, this, &Link::connectNow);
    connect(&socket_, &QLocalSocket::connected, this, [this] {
        attempts_ = 0;
        Q_EMIT upChanged(true);
    });
    connect(&socket_, &QLocalSocket::readyRead, this, &Link::read);
    connect(&socket_, &QLocalSocket::disconnected, this, [this] {
        const auto waiting = std::exchange(waiting_, {});
        for (const Waiter &waiter : waiting)
            if (waiter.context)
                waiter.done({}, text("the background service went away"));
        Q_EMIT upChanged(false);
        retry_.start(1000);
    });
    connect(&socket_, &QLocalSocket::errorOccurred, this, [this](QLocalSocket::LocalSocketError error) {
        if (error == QLocalSocket::PeerClosedError || socket_.state() == QLocalSocket::ConnectedState)
            return;
        if (attempts_++ == 0)
            spawnDaemon();
        // Quick while the daemon starts, then at ease.
        retry_.start(attempts_ < 20 ? 300 : 3000);
    });
}

void Link::start()
{
    connectNow();
}

void Link::connectNow()
{
    if (socket_.state() == QLocalSocket::UnconnectedState)
        socket_.connectToServer(paths::socketPath());
}

void Link::request(const QJsonObject &body, QObject *context, Done done)
{
    if (!up()) {
        done({}, text("not connected to the background service"));
        return;
    }
    const qint64 id = next_++;
    waiting_.insert(id, {context, std::move(done)});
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

void Link::read()
{
    while (socket_.canReadLine()) {
        QJsonParseError problem;
        const QJsonObject frame = QJsonDocument::fromJson(socket_.readLine(), &problem).object();
        if (problem.error != QJsonParseError::NoError) {
            qCWarning(LOG) << "[link] bad frame from the daemon:" << problem.errorString();
            continue;
        }
        const QString kind = frame["t"].toString();
        const QJsonObject body = frame["body"].toObject();
        if (kind == QLatin1String("ev")) {
            Q_EMIT event(body);
        } else if (kind == QLatin1String("res")) {
            const Waiter waiter = waiting_.take(frame["id"].toInteger());
            if (!waiter.context)
                continue;
            if (body["reply"].toString() == QLatin1String("error"))
                waiter.done({}, body["message"].toString());
            else
                waiter.done(body, {});
        }
    }
}

// Detached, so it outlives the window.
void Link::spawnDaemon()
{
    const QString beside = QCoreApplication::applicationDirPath() + QStringLiteral("/confluenced");
    QProcess daemon;
    daemon.setProgram(QFileInfo::exists(beside) ? beside : QStringLiteral("confluenced"));
    daemon.setStandardInputFile(QProcess::nullDevice());
    if (daemon.startDetached())
        qCInfo(LOG) << "[link] started" << daemon.program();
    else
        qCWarning(LOG) << "[link] cannot start" << daemon.program();
}
