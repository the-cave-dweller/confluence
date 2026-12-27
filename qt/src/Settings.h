// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#pragma once
#include <QJsonObject>
#include <QObject>
#include <QVariantMap>
#include <optional>

class Link;

// `Settings` in QML: how the daemon goes about downloads, storage, privacy and
// what else both interfaces share. The daemon has them; this is what it last
// told. How the program looks is not among them: that is `Theme`.
//
// A control shows `values` and calls `set` when the user moves it, and only
// then: what the daemon tells never causes a request. The change shows at once.
// Whatever comes of it, `changed` follows, so a control whose value was not
// taken goes back to the one in force.
class Settings : public QObject
{
    Q_OBJECT
    // Whether there are any: not with a daemon that is out of reach or knows
    // none.
    Q_PROPERTY(bool known READ known NOTIFY changed)
    // {group: {key: value}}, as in `Settings` of the protocol.
    Q_PROPERTY(QVariantMap values READ values NOTIFY changed)
    // What the daemon found out: whether the connection is metered, whether
    // there is a converter for voice messages.
    Q_PROPERTY(QVariantMap status READ status NOTIFY changed)

public:
    explicit Settings(Link *link, QObject *parent = nullptr);

    bool known() const { return !inForce_.isEmpty(); }
    QVariantMap values() const { return values_.toVariantMap(); }
    QVariantMap status() const { return status_.toVariantMap(); }
    // The same as they go over the wire.
    const QJsonObject &raw() const { return values_; }
    // The parts of a name. What is kept for each account, or each camera, goes
    // by its id, which may have a dot in it.
    Q_INVOKABLE static QStringList parts(const QString &name);
    // Has the daemon tell them again. That is when it looks at the machine
    // once more: a converter may have been installed.
    Q_INVOKABLE void ask();
    Q_INVOKABLE void chooseWhatsapp(const QString &mode);
    // Of the one in ARTON: its chats here, or only its own interface.
    Q_INVOKABLE void chooseNativeChats(bool chats);
    // One of them, by its group and key: `storage.images_days`.
    Q_INVOKABLE QVariant value(const QString &name) const;
    // Changes that one and no other.
    Q_INVOKABLE void set(const QString &name, const QJsonValue &value);
    // Changes several of one group. They are what the program remembers by
    // itself, so the user is not told when that fails.
    void remember(const QString &group, const QJsonObject &values);

    // Whether this device is on a connection that is paid by what goes over
    // it. The daemon listens to it only where it cannot ask the system itself.
    void setMetered(bool metered);

Q_SIGNALS:
    void changed();
    void whatsappChoice(bool success);
    void toast(const QString &text);

private:
    void chooseRoute(const QJsonObject &accounts);
    struct Change {
        QJsonObject changes;
        bool quietly = false;
    };
    QJsonValue at(const QString &name) const;
    void take(const QJsonObject &told);
    void change(const Change &change);
    void next();
    // Works out `values_`.
    void show();
    void hint();

    Link *link_;
    // What the daemon has, and what is shown: that with the changes that wait.
    QJsonObject inForce_, values_, status_;
    // In the order they were made. The daemon is asked for the first one.
    QList<Change> waiting_;
    bool asking_ = false;
    std::optional<bool> metered_;
};
