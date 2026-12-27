// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#pragma once
#include <QDBusVariant>
#include <QFileSystemWatcher>
#include <QObject>
#include <optional>

class Theme;

// `Motion` in QML: whether things move and for how long. Every animation takes
// its duration from here; with motion off they are zero, and Qt then puts the
// final value at once and still runs what follows the animation.
class Motion : public QObject
{
    Q_OBJECT
    Q_PROPERTY(bool on READ on NOTIFY changed)
    // Milliseconds; zero with motion off.
    Q_PROPERTY(int quick READ quick NOTIFY changed)
    Q_PROPERTY(int normal READ normal NOTIFY changed)
    Q_PROPERTY(int slow READ slow NOTIFY changed)
    // Of what goes down under a finger, and the size it has then.
    Q_PROPERTY(int press READ press NOTIFY changed)
    Q_PROPERTY(qreal pressed READ pressed NOTIFY changed)
    // Of a message that is pointed out.
    Q_PROPERTY(int flash READ flash NOTIFY changed)
    // Of one round of what has no end. That runs only while `on`, and is never
    // stopped by a length of zero: a mark that turns, a dot that says it is
    // recording, the rings of a call, and how much later the outer one begins;
    // the dots of who is writing, and how much later each begins.
    Q_PROPERTY(int turn READ turn CONSTANT)
    Q_PROPERTY(int beat READ beat CONSTANT)
    Q_PROPERTY(int breath READ breath CONSTANT)
    Q_PROPERTY(int breathLater READ breathLater CONSTANT)
    Q_PROPERTY(int wave READ wave CONSTANT)
    Q_PROPERTY(int waveLater READ waveLater CONSTANT)
    // What is done sooner than this does not say that it goes on.
    Q_PROPERTY(int patience READ patience CONSTANT)
    // Animated stickers: "always", "tap" or "never".
    Q_PROPERTY(QString media READ media NOTIFY changed)
    // What the user chose: "system", "on" or "off".
    Q_PROPERTY(QString choice READ choice NOTIFY changed)

public:
    explicit Motion(Theme *theme, QObject *parent = nullptr);

    struct Way {
        QString choice = QStringLiteral("system");
        bool on = true;
        // Factor of every length.
        qreal scale = 1;
        QString media = QStringLiteral("always");
        bool operator==(const Way &) const = default;
    };
    // What follows from the two settings, as they stand in the file, from
    // whether any part of the system asks for stillness, and from the factor
    // Plasma puts on the length of its own animations.
    static Way decide(const QString &choice, const QString &media, bool still, qreal factor);

    bool on() const { return way_.on; }
    int quick() const { return lasting(120); }
    int normal() const { return lasting(180); }
    int slow() const { return lasting(240); }
    int press() const { return lasting(90); }
    qreal pressed() const { return way_.on ? 0.92 : 1; }
    int flash() const { return lasting(900); }
    int turn() const { return 900; }
    int beat() const { return 1000; }
    int breath() const { return 1600; }
    int breathLater() const { return 200; }
    int wave() const { return 1100; }
    int waveLater() const { return 160; }
    int patience() const { return 150; }
    QString media() const { return way_.media; }
    QString choice() const { return way_.choice; }

Q_SIGNALS:
    void changed();

private Q_SLOTS:
    void settingChanged(const QString &group, const QString &key, const QDBusVariant &value);

private:
    int lasting(int ms) const { return way_.on ? qRound(ms * way_.scale) : 0; }
    void askPortal(const QString &group, const QString &key);
    void take(const QString &group, const QString &key, QVariant value);
    void update();

    Theme *theme_;
    QFileSystemWatcher watcher_;
    // What the desktop said, where it said something.
    std::optional<bool> enabled_, reduced_;
    Way way_;
};
