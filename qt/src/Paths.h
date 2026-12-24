// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#pragma once
#include <QDir>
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

inline QString socketPath()
{
    const QString runtime = qEnvironmentVariable("XDG_RUNTIME_DIR");
    return (runtime.isEmpty() ? cacheDir() + QLatin1String("/run") : runtime + QLatin1String("/confluence")) + QLatin1String("/daemon.sock");
}

} // namespace paths
