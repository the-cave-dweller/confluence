// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#pragma once
#include "Cameras.h"

#include <QDir>
#include <QFile>
#include <gst/gst.h>

// Puts a shell script in the place of a program the interface runs, in the
// test's own home.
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

// Has GStreamer know only the plugins that a camera made of a pattern and a
// microphone made of a tone need, and none that looks for devices. Before its
// first use. Whether it can be used.
inline bool startWithoutDevices()
{
    static const QStringList NEEDED{QStringLiteral("app"), QStringLiteral("audioconvert"), QStringLiteral("audioresample"), QStringLiteral("audiotestsrc"),
        QStringLiteral("coreelements"), QStringLiteral("ogg"), QStringLiteral("openh264"), QStringLiteral("opus"), QStringLiteral("videoconvert"),
        QStringLiteral("videoconvertscale"), QStringLiteral("videofilter"), QStringLiteral("videoparsersbad"), QStringLiteral("videorate"), QStringLiteral("videoscale"),
        QStringLiteral("videotestsrc"), QStringLiteral("x264")};
    const QString folder = QDir::homePath() + QStringLiteral("/gstreamer");
    QDir().mkpath(folder);
    for (const QString &name : NEEDED) {
        const QString file = QStringLiteral("/libgst%1.so").arg(name);
        if (QFile::exists(QStringLiteral(CONFLUENCE_GST_PLUGINS) + file))
            QFile::link(QStringLiteral(CONFLUENCE_GST_PLUGINS) + file, folder + file);
    }
    qputenv("GST_PLUGIN_SYSTEM_PATH_1_0", folder.toUtf8());
    qunsetenv("GST_PLUGIN_PATH_1_0");
    qunsetenv("GST_PLUGIN_PATH");
    return cameras::startGStreamer();
}

inline bool known(const char *element)
{
    GstElementFactory *factory = gst_element_factory_find(element);
    if (factory)
        gst_object_unref(factory);
    return factory != nullptr;
}

// Whether there is all that a camera takes, and no device.
inline bool withoutDevices()
{
    return startWithoutDevices() && known("videotestsrc") && known("h264parse") && (known("x264enc") || known("openh264enc"));
}

// The same for a microphone.
inline bool withATone()
{
    return startWithoutDevices() && known("audiotestsrc") && known("audioconvert") && known("audioresample") && known("opusenc") && known("oggmux");
}
