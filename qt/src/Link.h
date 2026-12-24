// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#pragma once
#include <QJsonObject>
#include <QLocalSocket>
#include <QMap>
#include <QObject>
#include <QPointer>
#include <QTimer>
#include <functional>

// The connection to the daemon: newline-delimited JSON over its socket. It
// starts the daemon when it is not running and reconnects by itself. On every
// connection it asks which protocol the daemon speaks.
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

    // Whether the daemon speaks another version of the protocol: it outlives
    // the window, so after an update the one running can be an older one.
    bool foreign() const { return foreign_; }

    // `done` is not called once `context` is gone. A request always ends: with
    // its reply, with an error, or when the connection does. Then all that
    // wait end in the order they were made.
    void request(const QJsonObject &body, QObject *context, Done done);
    // A request whose reply does not matter; failures are logged.
    void send(const QJsonObject &body);

    // Keeps back what the daemon reports, until `release` hands it on in the
    // order it came. A daemon that leaves a request without an answer must not
    // keep it back for good: after `holdMs` it is handed on by itself, right
    // after `overdue`.
    void hold();
    void release();
    // Tests shorten it.
    static inline int holdMs = 15'000;

Q_SIGNALS:
    void upChanged(bool up);
    // `foreign` is known for this connection.
    void greeted();
    // What is kept back will not wait any longer for what it was kept for.
    void overdue();
    void event(const QJsonObject &event);

private:
    struct Waiter {
        QPointer<QObject> context;
        Done done;
        // The kind of reply it reads; empty when any will do.
        QString kind;
    };
    void connectNow();
    void greet();
    void read();
    void finish(qint64 id, const QJsonObject &reply, const QString &problem);
    void failAll(const QString &error);
    void spawnDaemon();

    QLocalSocket socket_;
    QTimer retry_, limit_;
    QMap<qint64, Waiter> waiting_;
    qint64 next_ = 1;
    int attempts_ = 0;
    QList<QJsonObject> held_;
    bool holding_ = false, foreign_ = false;
};
