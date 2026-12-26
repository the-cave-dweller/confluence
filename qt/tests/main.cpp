// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#include "Log.h"
#include "Tests.h"

#include <QGuiApplication>
#include <QTemporaryDir>
#include <cstdio>

Q_LOGGING_CATEGORY(LOG, "confluence", QtInfoMsg)

// Runs one test, or all without a name. What follows goes to Qt Test:
//
//     confluence-qt-tests [NAME [FUNCTION...]]
int main(int argc, char **argv)
{
    // Nothing of the user is within reach: the home is new, there is no
    // display, the bus address leads nowhere and no daemon is started.
    const QTemporaryDir home;
    if (!home.isValid())
        return 1;
    for (const char *name : {"HOME", "XDG_RUNTIME_DIR"})
        qputenv(name, home.path().toUtf8());
    for (const char *name : {"CONFIG", "DATA", "CACHE", "STATE"})
        qputenv(QByteArray("XDG_").append(name).append("_HOME").constData(), home.filePath(QString::fromLatin1(name).toLower()).toUtf8());
    qputenv("QT_QPA_PLATFORM", "offscreen");
    qputenv("QT_QPA_PLATFORMTHEME", "");
    qputenv("DBUS_SESSION_BUS_ADDRESS", "unix:path=/nonexistent");
    qputenv("CONFLUENCE_KEEP_SERVICE", "1");
    qputenv("CONFLUENCE_AUDIO_SINK", "fakesink sync=true");
    // What is heard is a tone. See `withATone`.
    qputenv("CONFLUENCE_MICROPHONE", "audiotestsrc is-live=true");
    // No cameras, unless a test gives some: the system is never asked.
    qunsetenv("CONFLUENCE_CAMERA");
    qputenv("CONFLUENCE_CAMERAS", "[]");
    const QGuiApplication app(argc, argv);

    QStringList arguments = QCoreApplication::arguments();
    if (arguments.size() < 2) {
        int failed = 0;
        for (const auto &run : std::as_const(tests()))
            failed += run(arguments);
        return failed;
    }
    const QString name = arguments.takeAt(1);
    if (!tests().contains(name)) {
        std::fprintf(stderr, "there is no test %s\n", qPrintable(name));
        return 1;
    }
    return tests()[name](arguments);
}
