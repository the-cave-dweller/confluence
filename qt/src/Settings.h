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
// then: what the daemon tells never causes a request. Whatever comes of it,
// `changed` follows, so a control whose value was not taken goes back to the
// one in force.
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

    bool known() const { return !values_.isEmpty(); }
    QVariantMap values() const { return values_.toVariantMap(); }
    QVariantMap status() const { return status_.toVariantMap(); }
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
    void toast(const QString &text);

private:
    void take(const QJsonObject &told);
    void change(const QJsonObject &changes, bool quietly);
    void hint();

    Link *link_;
    QJsonObject values_, status_;
    std::optional<bool> metered_;
};
