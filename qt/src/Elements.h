// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#pragma once
#include <QProcess>
#include <optional>

// Whether GStreamer has an element here. Nothing when that cannot be told: its
// tools are not installed.
inline std::optional<bool> hasElement(const char *name)
{
    const int code = QProcess::execute(QStringLiteral("gst-inspect-1.0"), {QStringLiteral("--exists"), QLatin1String(name)});
    return code < 0 ? std::nullopt : std::optional(code == 0);
}
