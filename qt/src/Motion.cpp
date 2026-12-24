// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#include "Motion.h"

#include "Theme.h"

#include <QDBusConnection>
#include <QDBusMessage>
#include <QDBusPendingCallWatcher>
#include <QDBusPendingReply>
#include <QFileInfo>
#include <QGuiApplication>
#include <QSettings>
#include <QStandardPaths>
#include <QStyleHints>
#if QT_VERSION >= QT_VERSION_CHECK(6, 12, 0)
#include <QAccessibilityHints>
#endif
#include <algorithm>

namespace {

constexpr auto PORTAL = "org.freedesktop.portal.Desktop";
constexpr auto PATH = "/org/freedesktop/portal/desktop";
constexpr auto SETTINGS = "org.freedesktop.portal.Settings";
constexpr auto GNOME = "org.gnome.desktop.interface";
constexpr auto ANY = "org.freedesktop.appearance";

// The speed of animations chosen in Plasma: a factor of their length, where
// zero turns them off. The first file that has it wins, the user's before the
// system's. Read only in Plasma: elsewhere the file may be left from another day.
qreal plasmaFactor()
{
    if (!qEnvironmentVariable("XDG_CURRENT_DESKTOP").split(QLatin1Char(':')).contains(QLatin1String("KDE")))
        return 1;
    const QStringList files = QStandardPaths::locateAll(QStandardPaths::GenericConfigLocation, QStringLiteral("kdeglobals"));
    for (const QString &file : files) {
        const QVariant value = QSettings(file, QSettings::IniFormat).value(QStringLiteral("KDE/AnimationDurationFactor"));
        bool valid = false;
        const qreal factor = value.toString().toDouble(&valid);
        if (valid && factor >= 0)
            return factor;
    }
    return 1;
}

} // namespace

Motion::Motion(Theme *theme, QObject *parent)
    : QObject(parent)
    , theme_(theme)
{
    connect(theme, &Theme::changed, this, &Motion::update);
#if QT_VERSION >= QT_VERSION_CHECK(6, 12, 0)
    connect(QGuiApplication::styleHints()->accessibility(), &QAccessibilityHints::motionPreferenceChanged, this, &Motion::update);
#endif
    // Usually the file is replaced, which its directory tells and which ends
    // the watch on the file. One that is a link is written over at its other
    // end, which only the watch on the file sees.
    const QString folder = QStandardPaths::writableLocation(QStandardPaths::GenericConfigLocation), file = folder + QStringLiteral("/kdeglobals");
    const auto reread = [this, file] {
        if (!watcher_.files().contains(file) && QFileInfo::exists(file))
            watcher_.addPath(file);
        update();
    };
    watcher_.addPath(folder);
    connect(&watcher_, &QFileSystemWatcher::directoryChanged, this, reread);
    connect(&watcher_, &QFileSystemWatcher::fileChanged, this, reread);
    reread();
    QDBusConnection::sessionBus().connect(QLatin1String(PORTAL), QLatin1String(PATH), QLatin1String(SETTINGS), QStringLiteral("SettingChanged"),
                                          this, SLOT(settingChanged(QString,QString,QDBusVariant)));
    askPortal(QLatin1String(GNOME), QStringLiteral("enable-animations"));
    askPortal(QLatin1String(ANY), QStringLiteral("reduced-motion"));
}

void Motion::askPortal(const QString &group, const QString &key)
{
    QDBusMessage call = QDBusMessage::createMethodCall(QLatin1String(PORTAL), QLatin1String(PATH), QLatin1String(SETTINGS), QStringLiteral("Read"));
    call << group << key;
    // A desktop that has it is running it already.
    call.setAutoStartService(false);
    auto *waiting = new QDBusPendingCallWatcher(QDBusConnection::sessionBus().asyncCall(call), this);
    connect(waiting, &QDBusPendingCallWatcher::finished, this, [this, group, key](QDBusPendingCallWatcher *done) {
        const QDBusPendingReply<QDBusVariant> reply = *done;
        if (reply.isValid())
            take(group, key, reply.value().variant());
        done->deleteLater();
    });
}

void Motion::settingChanged(const QString &group, const QString &key, const QDBusVariant &value)
{
    take(group, key, value.variant());
}

void Motion::take(const QString &group, const QString &key, QVariant value)
{
    // `Read` wraps its answer twice.
    while (value.canConvert<QDBusVariant>())
        value = value.value<QDBusVariant>().variant();
    if (group == QLatin1String(GNOME) && key == QLatin1String("enable-animations"))
        enabled_ = value.toBool();
    else if (group == QLatin1String(ANY) && key == QLatin1String("reduced-motion"))
        reduced_ = value.toUInt() == 1;
    else
        return;
    update();
}

Motion::Way Motion::decide(const QString &choice, const QString &media, bool still, qreal factor)
{
    Way way;
    // A word this version does not know is as none.
    if (choice == QLatin1String("on") || choice == QLatin1String("off"))
        way.choice = choice;
    way.on = way.choice == QLatin1String("on") || (way.choice != QLatin1String("off") && !still && factor > 0);
    // Plasma may ask for faster ones; never slower than designed.
    if (way.choice == QLatin1String("system") && factor > 0)
        way.scale = std::min(factor, 1.0);
    // While nothing is chosen, stickers play on their own only where the rest
    // moves too.
    if (media == QLatin1String("always") || media == QLatin1String("tap") || media == QLatin1String("never"))
        way.media = media;
    else
        way.media = way.on ? QStringLiteral("always") : QStringLiteral("tap");
    return way;
}

void Motion::update()
{
    const QVariantMap look = theme_->look();
    // Any part of the system asking for stillness is enough.
    bool still = !enabled_.value_or(true) || reduced_.value_or(false);
#if QT_VERSION >= QT_VERSION_CHECK(6, 12, 0)
    still = still || QGuiApplication::styleHints()->accessibility()->motionPreference() == Qt::MotionPreference::ReducedMotion;
#endif
    const Way way = decide(look[QStringLiteral("motion")].toString(), look[QStringLiteral("media_motion")].toString(), still, plasmaFactor());
    if (way == way_)
        return;
    way_ = way;
    Q_EMIT changed();
}
