// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#include "WindowFile.h"

#include "Log.h"
#include "Paths.h"

#include <QFileInfo>
#include <QGuiApplication>
#include <QJsonDocument>
#include <QJsonObject>
#include <QQuickWindow>
#include <QSaveFile>
#include <QScreen>
#include <algorithm>

QString WindowSize::file()
{
    return paths::stateDir() + QStringLiteral("/window-qt.json");
}

WindowSize WindowSize::read(const QString &file)
{
    QFile kept(file);
    if (!kept.open(QIODevice::ReadOnly)) {
        if (kept.exists())
            qCWarning(LOG) << "[ui] reading the size of the window:" << kept.errorString();
        return {};
    }
    const QJsonDocument written = QJsonDocument::fromJson(kept.readAll());
    WindowSize out;
    const auto take = [object = written.object(), &out](const char *name, int &into) {
        const QJsonValue value = object[QLatin1String(name)];
        if (value.isUndefined())
            return true;
        into = value.toInt(-1);
        // What was written is a whole number, of whatever size.
        return value.isDouble() && value.toInt(-1) == value.toDouble();
    };
    const QJsonValue maximized = written["maximized"];
    if (!written.isObject() || !take("width", out.width) || !take("height", out.height) || !(maximized.isUndefined() || maximized.isBool())) {
        qCWarning(LOG) << "[ui] the file with the size of the window is not readable";
        return {};
    }
    out.maximized = maximized.toBool();
    return out;
}

WindowSize WindowSize::within(QSize screen) const
{
    const auto of = [](int size, int most, int least) { return std::max(most > 0 ? std::min(size, most) : size, least); };
    return {of(width, screen.width(), least.width()), of(height, screen.height(), least.height()), maximized};
}

void WindowSize::write(const QString &file) const
{
    const QJsonObject object{{"width", width}, {"height", height}, {"maximized", maximized}};
    QSaveFile out(file);
    if (!paths::makePrivate(QFileInfo(file).path()) || !out.open(QIODevice::WriteOnly) || out.write(QJsonDocument(object).toJson(QJsonDocument::Compact)) < 0 || !out.commit())
        qCWarning(LOG) << "[ui] keeping the size of the window:" << out.errorString();
}

WindowKeeper::WindowKeeper(QQuickWindow *window, const QString &file, QObject *parent)
    : QObject(parent)
    , window_(window)
    , file_(file)
{
    // Where the window will be is not known before it is there.
    QSize largest;
    const QList<QScreen *> screens = QGuiApplication::screens();
    for (const QScreen *screen : screens)
        largest = largest.expandedTo(screen->availableSize());
    size_ = WindowSize::read(file).within(largest);
    window->resize(size_.width, size_.height);
    // Whoever shows it, it fills the screen then.
    if (size_.maximized)
        window->setWindowStates(Qt::WindowMaximized);
    connect(window, &QWindow::widthChanged, this, &WindowKeeper::look);
    connect(window, &QWindow::heightChanged, this, &WindowKeeper::look);
    connect(window, &QWindow::windowStateChanged, this, &WindowKeeper::look);
}

void WindowKeeper::show()
{
    // `show` would have it as windows are here.
    if (size_.maximized)
        window_->setVisible(true);
    else
        window_->show();
}

void WindowKeeper::look()
{
    const Qt::WindowStates state = window_->windowStates();
    if (!window_->isVisible() || (state & Qt::WindowMinimized))
        return;
    size_.maximized = state & (Qt::WindowMaximized | Qt::WindowFullScreen);
    // The size of the whole screen is not the one it goes back to.
    if (!size_.maximized) {
        size_.width = window_->width();
        size_.height = window_->height();
    }
}

void WindowKeeper::keep()
{
    size_.write(file_);
}
