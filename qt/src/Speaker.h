// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#pragma once
#include <QObject>
#include <QVariantMap>
#include <optional>

// The loudspeaker of a phone, for calls. The phone's own call-audio service
// moves the sound between it and the earpiece; a desktop has no such thing.
class Speaker : public QObject
{
    Q_OBJECT
public:
    explicit Speaker(QObject *parent = nullptr);

    // Asks for the service. Until it answers there is nothing to choose.
    void look();
    // Whether the sound goes to it, as the service says. Nothing where there
    // is no such service.
    std::optional<bool> on() const { return on_; }
    // Has the sound go there, or back to the earpiece. What `on` says follows
    // the service.
    void turn(bool on);

Q_SIGNALS:
    void changed();

private Q_SLOTS:
    void propertiesChanged(const QString &interface, const QVariantMap &values, const QStringList &others);

private:
    void set(std::optional<bool> on);

    bool looked_ = false;
    std::optional<bool> on_;
};
