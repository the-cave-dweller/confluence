// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#pragma once
#include <QDir>
#include <QEvent>
#include <QEventPoint>
#include <QMimeData>
#include <QObject>
#include <QPointF>
#include <QQuickItem>
#include <QQuickWindow>
#include <memory>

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
    // The mouse is over it, and no button is down.
    Q_INVOKABLE bool hover(const QString &name, int nth = 0);
    // The next press goes so far from the middle of its item.
    Q_INVOKABLE void off(int x, int y) { off_ = QPointF(x, y); }
    // With the other button of the mouse.
    Q_INVOKABLE bool tapOther(const QString &name, int nth = 0);
    Q_INVOKABLE bool press(const QString &name, int nth = 0);
    // While the button is down, so far from where it is.
    Q_INVOKABLE void move(int x, int y, int ms = 200);
    Q_INVOKABLE void release();
    // The system takes the finger away, as for a gesture of its own.
    Q_INVOKABLE void cancel();
    // From the middle of an item, as a finger draws; `ms` is what it takes.
    // After `hold` it is still down.
    Q_INVOKABLE bool hold(const QString &name, int x, int y, int ms = 200, int nth = 0);
    Q_INVOKABLE bool drag(const QString &name, int x, int y, int ms = 200, int nth = 0);
    Q_INVOKABLE bool tapTwice(const QString &name, int nth = 0);
    // A finger on a touch screen, which goes so far from the middle of an item
    // and is still down until `lift`.
    Q_INVOKABLE bool pull(const QString &name, int x, int y, int nth = 0);
    Q_INVOKABLE void lift();
    // Turns the wheel by one notch over an item, with Ctrl held.
    Q_INVOKABLE bool wheel(const QString &name, bool up);
    // What of an item sticks out at a side of it, or nothing.
    Q_INVOKABLE QString overflow(const QString &name, int nth = 0) const;
    Q_INVOKABLE void type(const QString &text);
    Q_INVOKABLE void key(int key, int modifiers = 0);
    // What another program leaves in the clipboard.
    Q_INVOKABLE void copyFiles(const QStringList &paths);
    Q_INVOKABLE void copyPicture(const QString &path);
    // Files, or a text, are held over the middle of an item, and let go there.
    Q_INVOKABLE bool carry(const QString &name, const QStringList &paths);
    Q_INVOKABLE bool carryText(const QString &name, const QString &text);
    Q_INVOKABLE void letDrop();
    // Writes over a file, as another program would.
    Q_INVOKABLE void write(const QString &path, const QString &text);
    Q_INVOKABLE QString read(const QString &path) const;
    Q_INVOKABLE void close() { window_->close(); }
    // The text cursor stands still unless it is asked for: no picture depends on
    // when it was taken.
    Q_INVOKABLE void blink(bool on);
    Q_INVOKABLE void finish(int code = 0);
    Q_INVOKABLE QString option(const QString &name) const { return qEnvironmentVariable(("CONFLUENCE_QT_TOUR_" + name).toLatin1().constData()); }

private:
    void mouse(QEvent::Type type, Qt::MouseButton button, Qt::MouseButtons buttons);
    void touch(QEventPoint::State state);
    // Takes the hand to the middle of an item, or as far from it as `off` said.
    // Without the item the run ends.
    bool aim(const QString &name, int nth);
    bool carry(const QString &name, std::unique_ptr<QMimeData> data);
    QQuickWindow *window_;
    QDir out_;
    QPointF at_, off_;
    // When the last event of the mouse happened: what tells a tap from two.
    quint64 time_ = 0;
    // What `carry` has.
    std::unique_ptr<QMimeData> carried_;
};
