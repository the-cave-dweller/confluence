// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#pragma once
#include <QDir>
#include <QFile>
#include <QString>

// Well-known locations, the same as in `confluence_core::paths`.
namespace paths {

inline QString xdg(const char *variable, const char *fallback)
{
    const QString value = qEnvironmentVariable(variable);
    return (value.isEmpty() ? QDir::homePath() + QLatin1Char('/') + QLatin1String(fallback) : value) + QLatin1String("/confluence");
}

inline QString configDir() { return xdg("XDG_CONFIG_HOME", ".config"); }
inline QString cacheDir() { return xdg("XDG_CACHE_HOME", ".cache"); }
inline QString stateDir() { return xdg("XDG_STATE_HOME", ".local/state"); }

inline QString socketPath()
{
    const QString runtime = qEnvironmentVariable("XDG_RUNTIME_DIR");
    return (runtime.isEmpty() ? cacheDir() + QLatin1String("/run") : runtime + QLatin1String("/confluence")) + QLatin1String("/daemon.sock");
}

// Makes a folder only the user can enter, and those missing on the way to it
// just as private.
inline bool makePrivate(const QString &folder)
{
    constexpr QFile::Permissions own = QFile::ReadOwner | QFile::WriteOwner | QFile::ExeOwner;
    if (!QFileInfo::exists(folder)) {
        const QString parent = QFileInfo(folder).path();
        if ((!QFileInfo::exists(parent) && !makePrivate(parent)) || !QDir().mkdir(folder, own))
            return false;
    }
    return QFileInfo(folder).isDir() && QFile::setPermissions(folder, own);
}

// Where the files made for sending with an account wait. Empty when it cannot
// be made, or when that is not the name of one folder.
inline QString outgoingDir(const QString &account)
{
    if (account.isEmpty() || account == QLatin1String(".") || account == QLatin1String("..") || account.contains(QLatin1Char('/')))
        return {};
    const QString folder = QStringLiteral("%1/media/%2/outgoing").arg(cacheDir(), account);
    return makePrivate(folder) ? folder : QString();
}

} // namespace paths
