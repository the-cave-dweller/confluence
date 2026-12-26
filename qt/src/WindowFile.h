// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#pragma once
#include <QObject>
#include <QSize>
#include <QString>

class QQuickWindow;

// How large the window was left, kept in a file of this program: another one
// that shows the same chats has a size of its own.
struct WindowSize {
    // The least that the window can be made.
    static constexpr QSize least{300, 360};

    int width = 1000, height = 700;
    // It filled the screen. The size is the one it has when it no longer does.
    bool maximized = false;
    bool operator==(const WindowSize &) const = default;

    // The file, in the folder for the state.
    static QString file();
    // What the file says. The usual size when it is missing or cannot be
    // understood.
    static WindowSize read(const QString &file);
    // The same with a place on a screen: it may have been another one, that
    // was larger. No screen has an empty size.
    WindowSize within(QSize screen) const;
    void write(const QString &file) const;
};

// Gives the window the size it was left with, and keeps the one it is left
// with. It is made while the window is not yet on the screen.
class WindowKeeper : public QObject
{
    Q_OBJECT
public:
    WindowKeeper(QQuickWindow *window, const QString &file, QObject *parent = nullptr);
    // Shows it as it was left.
    void show();
    void keep();

private:
    void look();

    QQuickWindow *window_;
    QString file_;
    WindowSize size_;
};
