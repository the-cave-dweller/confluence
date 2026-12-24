// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#include "Tour.h"

#include "Log.h"

#include <QCoreApplication>
#include <QFile>
#include <QImage>
#include <QKeyEvent>
#include <QMouseEvent>
#include <algorithm>

namespace {

void collect(QQuickItem *item, const QString &name, QList<QQuickItem *> &out)
{
    if (!item->isVisible() || item->opacity() == 0)
        return;
    if (item->objectName() == name)
        out.append(item);
    const QList<QQuickItem *> children = item->childItems();
    for (QQuickItem *child : children)
        collect(child, name, out);
}

} // namespace

Tour::Tour(QQuickWindow *window, QObject *parent)
    : QObject(parent)
    , window_(window)
    , out_(qEnvironmentVariable("CONFLUENCE_QT_TOUR_OUT", QStringLiteral(".")))
{
}

void Tour::resize(int width, int height)
{
    window_->resize(width, height);
}

void Tour::shot(const QString &name)
{
    const QString file = out_.filePath(name + QStringLiteral(".png"));
    if (!window_->grabWindow().save(file))
        qCWarning(LOG) << "[tour] cannot save" << file;
}

QQuickItem *Tour::find(const QString &name, int nth) const
{
    QList<QQuickItem *> all;
    collect(window_->contentItem(), name, all);
    // In the order they are read.
    std::stable_sort(all.begin(), all.end(), [](QQuickItem *a, QQuickItem *b) {
        const QPointF p = a->mapToScene({}), q = b->mapToScene({});
        return p.y() != q.y() ? p.y() < q.y() : p.x() < q.x();
    });
    if (nth < 0)
        nth += int(all.size());
    return all.value(nth);
}

void Tour::mouse(QEvent::Type type, Qt::MouseButton button, Qt::MouseButtons buttons)
{
    QMouseEvent event(type, at_, window_->mapToGlobal(at_), button, buttons, Qt::NoModifier);
    QCoreApplication::sendEvent(window_, &event);
}

bool Tour::press(const QString &name, int nth)
{
    QQuickItem *item = find(name, nth);
    if (!item) {
        qCWarning(LOG) << "[tour] there is no" << name << nth;
        shot(QStringLiteral("failed"));
        finish(1);
        return false;
    }
    at_ = item->mapToScene(QPointF(item->width() / 2, item->height() / 2));
    if (!QRectF({0, 0}, QSizeF(window_->size())).contains(at_)) {
        qCWarning(LOG) << "[tour]" << name << nth << "is outside the window" << at_;
        shot(QStringLiteral("failed"));
        finish(1);
        return false;
    }
    mouse(QEvent::MouseMove, Qt::NoButton, Qt::NoButton);
    mouse(QEvent::MouseButtonPress, Qt::LeftButton, Qt::LeftButton);
    return true;
}

void Tour::release()
{
    mouse(QEvent::MouseButtonRelease, Qt::LeftButton, Qt::NoButton);
}

bool Tour::tap(const QString &name, int nth)
{
    if (!press(name, nth))
        return false;
    release();
    return true;
}

void Tour::type(const QString &text)
{
    for (const QChar c : text) {
        QKeyEvent down(QEvent::KeyPress, 0, Qt::NoModifier, QString(c)), up(QEvent::KeyRelease, 0, Qt::NoModifier, QString(c));
        QCoreApplication::sendEvent(window_, &down);
        QCoreApplication::sendEvent(window_, &up);
    }
}

void Tour::key(int key)
{
    QKeyEvent down(QEvent::KeyPress, key, Qt::NoModifier), up(QEvent::KeyRelease, key, Qt::NoModifier);
    QCoreApplication::sendEvent(window_, &down);
    QCoreApplication::sendEvent(window_, &up);
}

void Tour::write(const QString &path, const QString &text)
{
    QFile file(path);
    if (!file.open(QIODevice::WriteOnly) || file.write(text.toUtf8()) < 0)
        qCWarning(LOG) << "[tour] cannot write" << path;
}

void Tour::finish(int code)
{
    QMetaObject::invokeMethod(qApp, [code] { QCoreApplication::exit(code); }, Qt::QueuedConnection);
}
