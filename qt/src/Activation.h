// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#pragma once
#include <QDBusAbstractAdaptor>
#include <QDBusVariant>
#include <QObject>
#include <QVariantMap>

// The program on the session bus, as `org.freedesktop.Application` describes:
// one instance, started and brought to the front by the desktop, and opened on
// a chat by the daemon. Without a bus the program is a plain one.
class Activation : public QObject
{
    Q_OBJECT
public:
    enum State { Alone, First, Forwarded };

    explicit Activation(QObject *parent = nullptr);
    // Takes the name, or passes the request on to who has it.
    State claim(const QString &account, const QString &chat);

Q_SIGNALS:
    void activated(const QString &token);
    void chatRequested(const QString &account, const QString &chat);
    void actionRequested(const QString &name, const QString &parameter);
};

class ApplicationAdaptor : public QDBusAbstractAdaptor
{
    Q_OBJECT
    Q_CLASSINFO("D-Bus Interface", "org.freedesktop.Application")
public:
    explicit ApplicationAdaptor(Activation *owner);

public Q_SLOTS:
    void Activate(const QVariantMap &platform);
    void Open(const QStringList &addresses, const QVariantMap &platform);
    void ActivateAction(const QString &name, const QVariantList &parameter, const QVariantMap &platform);

private:
    Activation *owner_;
};
