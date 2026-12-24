// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#pragma once
#include "Starter.h"

#include <QJsonObject>
#include <QLocalSocket>
#include <QMap>
#include <QObject>
#include <QPointer>
#include <QStringList>
#include <QTimer>
#include <functional>
#include <optional>

// The connection to the daemon: newline-delimited JSON over its socket. It
// starts the daemon when it is not running and reconnects by itself. On every
// connection it asks which protocol the daemon speaks and what it can do.
//
// The daemon outlives the window, so after an update the one running can be an
// older one. It is asked to end, once in a run of this program and never
// during a call, and the one installed then starts like any that is not there.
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

    // What to do about the daemon that answered.
    enum class Standing {
        // It goes with this program, or does well enough.
        Fits,
        // It is of another version, and nothing keeps it from being replaced.
        Replace,
        // It lacks what this program needs and stays: the user is told.
        Unfit,
    };
    // By its answer to `hello` and the calls under way, which it may not have
    // told.
    static Standing judge(const QJsonObject &hello, std::optional<qsizetype> calls, bool mayReplace);
    // Whether the daemon is one that is `Unfit`.
    bool foreign() const { return foreign_; }
    // Whether to say that the daemon is not there: it had some time to come up
    // and there is none. One that goes each time before it was of any use, as
    // `release` tells, does not get that time anew.
    bool away() const { return away_; }
    // Gives it that time once more, and has one started if there is none.
    void tryAgain();
    // Asks the daemon that is there to end, because the user wants it. The one
    // installed then starts like any that is not there.
    void replace();
    // Whether it has something, by its name in `ipc::feature` of the core.
    // What it lacks is not asked of it, nor shown. Nothing until `greeted`.
    bool has(const QString &feature) const { return features_ && features_->contains(feature); }
    // All of it. Nothing while there is no daemon, or it did not answer yet.
    const std::optional<QStringList> &features() const { return features_; }

    // `done` is not called once `context` is gone. A request always ends: with
    // its reply, with an error, or when the connection does. Then all that
    // wait end in the order they were made.
    void request(const QJsonObject &body, QObject *context, Done done);
    // A request whose reply does not matter; failures are logged.
    void send(const QJsonObject &body);

    // Keeps back what the daemon reports, until `release` hands it on in the
    // order it came. A daemon that leaves a request without an answer must not
    // keep it back for good: after `holdMs` it is handed on by itself, right
    // after `overdue`. With that the connection counts as a good one.
    void hold();
    void release();
    // Tests shorten them. The second one is how long it takes to be `away`.
    static inline int holdMs = 15'000, awayMs = 5'000;

Q_SIGNALS:
    void upChanged(bool up);
    void awayChanged();
    // `foreign` and `has` are known for this connection. It does not come
    // from a daemon that is being replaced.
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
    // Gives the daemon `awayMs` from now on.
    void expect();
    // That time is over.
    void giveUp();
    // This connection was of use: the daemon gets its time anew after it.
    void served();
    void setAway(bool away);
    void greet();
    void settle(const QJsonObject &hello, std::optional<qsizetype> calls);
    void read();
    void finish(qint64 id, const QJsonObject &reply, const QString &problem);
    void failAll(const QString &error);

    QLocalSocket socket_;
    Starter starter_;
    QTimer retry_, limit_, patience_;
    QMap<qint64, Waiter> waiting_;
    qint64 next_ = 1;
    int attempts_ = 0;
    QList<QJsonObject> held_;
    std::optional<QStringList> features_;
    // The daemon that is there is neither replaced nor started. For tests.
    const bool keep_ = qgetenv("CONFLUENCE_KEEP_SERVICE") == "1";
    // Set once a daemon was asked to end: the next one would be no better.
    bool replaced_ = false;
    bool holding_ = false, foreign_ = false, away_ = false;
    // The time the daemon had was over before a connection was of any use.
    bool late_ = false;
};
