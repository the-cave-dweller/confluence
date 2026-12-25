// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#include "Speaker.h"

#include "Log.h"

#include <QDBusConnection>
#include <QDBusMessage>
#include <QDBusPendingCallWatcher>
#include <QDBusPendingReply>
#include <QDBusServiceWatcher>

namespace {

// Its name on the bus, which is also that of its interface.
const QString NAME = QStringLiteral("org.mobian_project.CallAudio"), PATH = QStringLiteral("/org/mobian_project/CallAudio"),
              PROPERTIES = QStringLiteral("org.freedesktop.DBus.Properties"), STATE = QStringLiteral("SpeakerState");
// What `SpeakerState` says of a loudspeaker that is on: 0 is off, and 255 that
// it is not known.
constexpr uint ON = 1;
constexpr int PATIENCE_MS = 5'000;

} // namespace

Speaker::Speaker(QObject *parent)
    : QObject(parent)
{
}

void Speaker::look()
{
    QDBusConnection bus = QDBusConnection::sessionBus();
    if (!bus.isConnected())
        return;
    if (!std::exchange(looked_, true)) {
        bus.connect(NAME, PATH, PROPERTIES, QStringLiteral("PropertiesChanged"), this, SLOT(propertiesChanged(QString, QVariantMap, QStringList)));
        auto *there = new QDBusServiceWatcher(NAME, bus, QDBusServiceWatcher::WatchForUnregistration, this);
        connect(there, &QDBusServiceWatcher::serviceUnregistered, this, [this] { set(std::nullopt); });
    }
    QDBusMessage ask = QDBusMessage::createMethodCall(NAME, PATH, PROPERTIES, QStringLiteral("Get"));
    ask << NAME << STATE;
    auto *answer = new QDBusPendingCallWatcher(bus.asyncCall(ask, PATIENCE_MS), this);
    connect(answer, &QDBusPendingCallWatcher::finished, this, [this, answer] {
        answer->deleteLater();
        const QDBusPendingReply<QDBusVariant> reply = *answer;
        if (reply.isError())
            return;
        if (!on_)
            qCInfo(LOG) << "[call] the phone's call-audio service answers";
        set(reply.value().variant().toUInt() == ON);
    });
}

void Speaker::propertiesChanged(const QString &interface, const QVariantMap &values, const QStringList &)
{
    if (interface == NAME && values.contains(STATE))
        set(values[STATE].toUInt() == ON);
}

void Speaker::set(std::optional<bool> on)
{
    if (on == on_)
        return;
    on_ = on;
    Q_EMIT changed();
}

void Speaker::turn(bool on)
{
    QDBusMessage call = QDBusMessage::createMethodCall(NAME, PATH, NAME, QStringLiteral("EnableSpeaker"));
    call << on;
    auto *answer = new QDBusPendingCallWatcher(QDBusConnection::sessionBus().asyncCall(call, PATIENCE_MS), this);
    connect(answer, &QDBusPendingCallWatcher::finished, this, [answer] {
        answer->deleteLater();
        const QDBusPendingReply<bool> reply = *answer;
        if (reply.isError())
            qCWarning(LOG) << "[call] loudspeaker:" << reply.error().message();
        else if (!reply.value())
            qCWarning(LOG) << "[call] loudspeaker: the call-audio service did not do it";
    });
}
