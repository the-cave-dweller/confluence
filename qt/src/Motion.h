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
