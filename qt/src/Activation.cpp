// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#include "Activation.h"

#include "Log.h"

#include <QDBusArgument>
#include <QDBusConnection>
#include <QDBusConnectionInterface>
#include <QDBusMessage>
#include <QDBusMetaType>

namespace {

const QString NAME = QStringLiteral("app.confluence.Confluence");
const QString PATH = QStringLiteral("/app/confluence/Confluence");
const QString INTERFACE = QStringLiteral("org.freedesktop.Application");

} // namespace

// A chat as the daemon names it: account and chat, (ss) on the bus.
struct ChatName {
    QString account, chat;
};
Q_DECLARE_METATYPE(ChatName)

static QDBusArgument &operator<<(QDBusArgument &out, const ChatName &name)
{
    out.beginStructure();
    out << name.account << name.chat;
    out.endStructure();
    return out;
}

static const QDBusArgument &operator>>(const QDBusArgument &in, ChatName &name)
{
    in.beginStructure();
    in >> name.account >> name.chat;
    in.endStructure();
    return in;
}

Activation::Activation(QObject *parent)
    : QObject(parent)
{
}

Activation::State Activation::claim(const QString &account, const QString &chat)
{
    QDBusConnection bus = QDBusConnection::sessionBus();
    if (!bus.isConnected()) {
        qCInfo(LOG) << "[bus] no session bus: running on its own";
        return Alone;
    }
    qDBusRegisterMetaType<ChatName>();
    // The object first: a call may come as soon as the name is ours.
    new ApplicationAdaptor(this);
    bus.registerObject(PATH, this);
    const auto reply = bus.interface()->registerService(NAME, QDBusConnectionInterface::DontQueueService, QDBusConnectionInterface::DontAllowReplacement);
    if (reply.isValid() && reply.value() == QDBusConnectionInterface::ServiceRegistered)
        return First;
    if (!reply.isValid()) {
        qCWarning(LOG) << "[bus] cannot take the name:" << reply.error().message();
        return Alone;
    }

    // What the desktop gave this start lets the other window come forward.
    QVariantMap platform;
    if (const QString token = qEnvironmentVariable("XDG_ACTIVATION_TOKEN", qEnvironmentVariable("DESKTOP_STARTUP_ID")); !token.isEmpty())
        platform = {{"activation-token", token}, {"desktop-startup-id", token}};
    QDBusMessage call;
    if (chat.isEmpty()) {
        call = QDBusMessage::createMethodCall(NAME, PATH, INTERFACE, QStringLiteral("Activate"));
        call << platform;
    } else {
        call = QDBusMessage::createMethodCall(NAME, PATH, INTERFACE, QStringLiteral("ActivateAction"));
        call << QStringLiteral("open-chat") << QVariantList{QVariant::fromValue(ChatName{account, chat})} << platform;
    }
    const QDBusMessage answer = bus.call(call, QDBus::Block, 5000);
    if (answer.type() == QDBusMessage::ErrorMessage)
        qCWarning(LOG) << "[bus] the running instance does not answer:" << answer.errorMessage();
    return Forwarded;
}

ApplicationAdaptor::ApplicationAdaptor(Activation *owner)
    : QDBusAbstractAdaptor(owner)
    , owner_(owner)
{
}

void ApplicationAdaptor::Activate(const QVariantMap &platform)
{
    Q_EMIT owner_->activated(platform[QStringLiteral("activation-token")].toString());
}

void ApplicationAdaptor::Open(const QStringList &, const QVariantMap &platform)
{
    // There is no kind of file it opens.
    Activate(platform);
}

void ApplicationAdaptor::ActivateAction(const QString &name, const QVariantList &parameter, const QVariantMap &platform)
{
    if (name != QLatin1String("open-chat")) {
        if (const QString token = platform[QStringLiteral("activation-token")].toString(); !token.isEmpty())
            qputenv("XDG_ACTIVATION_TOKEN", token.toUtf8());
        Q_EMIT owner_->actionRequested(name, parameter.value(0).toString());
        return;
    }
    const QVariant value = parameter.value(0);
    if (!value.canConvert<QDBusArgument>() || value.value<QDBusArgument>().currentSignature() != QLatin1String("(ss)")) {
        qCWarning(LOG) << "[bus] open-chat without a chat";
        return;
    }
    const auto chat = qdbus_cast<ChatName>(value.value<QDBusArgument>());
    Q_EMIT owner_->activated(platform[QStringLiteral("activation-token")].toString());
    Q_EMIT owner_->chatRequested(chat.account, chat.chat);
}
