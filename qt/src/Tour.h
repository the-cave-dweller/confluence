// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#pragma once
#include <QDir>
#include <QObject>
#include <QPointF>
#include <QQuickItem>
#include <QQuickWindow>

// For tests only: `tour` in the QML file CONFLUENCE_QT_TOUR names, which
// drives the window as a hand would and saves what it shows. See
// tests/qt_tour.qml.
class Tour : public QObject
{
    Q_OBJECT
public:
    Tour(QQuickWindow *window, QObject *parent);

    Q_INVOKABLE void resize(int width, int height);
    Q_INVOKABLE void shot(const QString &name);
    // The visible item with this objectName, the `nth` of them.
    Q_INVOKABLE QQuickItem *find(const QString &name, int nth = 0) const;
    Q_INVOKABLE bool tap(const QString &name, int nth = 0);
    Q_INVOKABLE bool press(const QString &name, int nth = 0);
    Q_INVOKABLE void release();
    Q_INVOKABLE void type(const QString &text);
    Q_INVOKABLE void key(int key);
    // Writes over a file, as another program would.
    Q_INVOKABLE void write(const QString &path, const QString &text);
    Q_INVOKABLE void finish(int code = 0);
    Q_INVOKABLE QString option(const QString &name) const { return qEnvironmentVariable(("CONFLUENCE_QT_TOUR_" + name).toLatin1().constData()); }

private:
    void mouse(QEvent::Type type, Qt::MouseButton button, Qt::MouseButtons buttons);
    QQuickWindow *window_;
    QDir out_;
    QPointF at_;
};
