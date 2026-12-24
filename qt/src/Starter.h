// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#pragma once
#include <QElapsedTimer>
#include <QObject>
#include <QTimer>
#include <functional>
#include <optional>

// Starts the daemon when nothing listens at its socket. A program that was
// installed asks systemd for the unit of its package, which looks after the
// daemon better than a program can, and starts the daemon itself when that
// does not bring it up. From anywhere else the daemon is the one next to the
// program: that is the one it goes with.
class Starter : public QObject
{
    Q_OBJECT
public:
    // What systemd answers to `systemctl --user ARGUMENTS`; nothing when it
    // refuses, takes too long or is not there.
    using Answer = std::function<void(const std::optional<QString> &)>;
    using Systemd = std::function<void(const QStringList &arguments, const Answer &answer)>;

    // Starts what this program goes with.
    explicit Starter(QObject *parent = nullptr);
    // For tests, which start nothing.
    Starter(bool installed, Systemd systemd, std::function<void()> run, QObject *parent = nullptr);

    void begin();
    // The daemon is there.
    void end();

    // Whether the daemon that systemd was asked for may still come up, by the
    // `ActiveState` of its unit. The unit can end at once and well: the user
    // may have chosen not to have the service start with the session.
    static bool stillStarting(const std::optional<QString> &state, qint64 waitedMs);

private:
    void look();

    const bool installed_;
    const Systemd systemd_;
    const std::function<void()> run_;
    QElapsedTimer asked_;
    QTimer again_;
    // Goes up when an answer that is on its way no longer matters.
    int round_ = 0;
};
