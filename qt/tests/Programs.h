// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#pragma once
#include <QDir>
#include <QFile>

// Puts a shell script in the place of a program the interface runs, in the
// test's own home: no test opens a microphone or needs GStreamer.
inline void standIn(const QString &program, const QByteArray &script)
{
    const QString folder = QDir::homePath() + QStringLiteral("/bin");
    QDir().mkpath(folder);
    QFile file(folder + QLatin1Char('/') + program);
    if (!file.open(QIODevice::WriteOnly | QIODevice::Truncate) || file.write("#!/bin/sh\n" + script) < 0 || !file.setPermissions(QFile::ReadOwner | QFile::WriteOwner | QFile::ExeOwner))
        qFatal("the test cannot write %s", qPrintable(file.fileName()));
    const QByteArray path = qgetenv("PATH"), own = folder.toUtf8() + ':';
    if (!path.startsWith(own))
        qputenv("PATH", own + path);
}
