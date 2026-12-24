// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#pragma once
#include <QHash>
#include <QJsonObject>
#include <QLocalSocket>
#include <QObject>
#include <QPointer>
#include <QTimer>
#include <functional>

// The connection to the daemon: newline-delimited JSON over its socket. It
// starts the daemon when it is not running and reconnects by itself.
class Link : public QObject
{
    Q_OBJECT
public:
    // Gets the reply, or a complaint and an empty reply.
    using Done = std::function<void(const QJsonObject &reply, const QString &error)>;

    explicit Link(QObject *parent = nullptr);
    // Closing the socket would call back into what is already gone.
    ~Link() override { socket_.disconnect(this); }
    void start();
    bool up() const { return socket_.state() == QLocalSocket::ConnectedState; }

    // `done` is not called once `context` is gone.
    void request(const QJsonObject &body, QObject *context, Done done);
    // A request whose reply does not matter; failures are logged.
    void send(const QJsonObject &body);

Q_SIGNALS:
    void upChanged(bool up);
    void event(const QJsonObject &event);

private:
    struct Waiter {
        QPointer<QObject> context;
        Done done;
    };
    void connectNow();
    void read();
    void spawnDaemon();

    QLocalSocket socket_;
    QTimer retry_;
    QHash<qint64, Waiter> waiting_;
    qint64 next_ = 1;
    int attempts_ = 0;
};
