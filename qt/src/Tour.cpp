// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#include "Tour.h"

#include "Log.h"

#include <QClipboard>
#include <QCoreApplication>
#include <QDateTime>
#include <QDragEnterEvent>
#include <QFile>
#include <QGuiApplication>
#include <QImage>
#include <QKeyEvent>
#include <QMetaObject>
#include <QMouseEvent>
#include <QPointingDevice>
#include <QStyleHints>
#include <QTimer>
#include <QUrl>
#include <QWheelEvent>
#include <algorithm>
#include <utility>

// What Qt Test touches a window with; that library is not part of the program.
// It is not among what Qt promises to keep, and the program goes without it.
QT_BEGIN_NAMESPACE
Q_GUI_EXPORT __attribute__((weak)) bool qt_handleTouchEventv2(QWindow *window, const QPointingDevice *device, const QList<QEventPoint> &points, Qt::KeyboardModifiers modifiers);
QT_END_NAMESPACE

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

// The first thing in an item that is drawn beyond `edges` at a side. What is
// cut there anyway does not matter.
QString outside(QQuickItem *item, const QRectF &edges)
{
    const QList<QQuickItem *> children = item->childItems();
    for (QQuickItem *child : children) {
        if (!child->isVisible() || child->opacity() == 0)
            continue;
        // A text can be wider than its item.
        const QVariant written = child->property("contentWidth");
        const bool text = child->inherits("QQuickText");
        const qreal width = text ? std::max(child->width(), written.toReal()) : child->width();
        const QRectF place = child->mapRectToScene({0, 0, width, child->height()});
        if (width > 0 && child->height() > 0 && (place.left() < edges.left() - 1 || place.right() > edges.right() + 1))
            return QStringLiteral("%1 %2 \"%3\": %4 to %5 of %6 to %7")
                .arg(QLatin1String(child->metaObject()->className()), child->objectName(), text ? child->property("text").toString().left(40) : QString())
                .arg(place.left()).arg(place.right()).arg(edges.left()).arg(edges.right());
        if (child->clip())
            continue;
        if (const QString found = outside(child, edges); !found.isEmpty())
            return found;
    }
    return {};
}

} // namespace

Tour::Tour(QQuickWindow *window, QObject *parent)
    : QObject(parent)
    , window_(window)
    , out_(qEnvironmentVariable("CONFLUENCE_QT_TOUR_OUT", QStringLiteral(".")))
{
    blink(false);
}

void Tour::blink(bool on)
{
    QGuiApplication::styleHints()->setCursorFlashTime(on ? 1000 : 0);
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
    time_ = std::max(time_ + 1, quint64(QDateTime::currentMSecsSinceEpoch()));
    QMouseEvent event(type, at_, window_->mapToGlobal(at_), button, buttons, Qt::NoModifier);
    event.setTimestamp(time_);
    QCoreApplication::sendEvent(window_, &event);
}

void Tour::touch(QEventPoint::State state)
{
    using Is = QInputDevice::Capability;
    static const QPointingDevice screen(QStringLiteral("a finger"), 1, QInputDevice::DeviceType::TouchScreen, QPointingDevice::PointerType::Finger, Is::Position | Is::Area, 10, 0);
    if (qt_handleTouchEventv2)
        qt_handleTouchEventv2(window_, &screen, {QEventPoint(1, state, at_, window_->mapToGlobal(at_))}, Qt::NoModifier);
    else
        qCWarning(LOG) << "[tour] this Qt has nothing to touch the window with";
}

bool Tour::pull(const QString &name, int x, int y, int nth)
{
    if (!aim(name, nth))
        return false;
    const QPointF from = at_;
    touch(QEventPoint::State::Pressed);
    // Each in a frame of its own: those of one frame arrive as one.
    constexpr int steps = 10;
    for (int i = 1; i <= steps; ++i)
        QTimer::singleShot(16 * i, this, [this, to = from + QPointF(x, y) * i / steps] {
            at_ = to;
            touch(QEventPoint::State::Updated);
        });
    return true;
}

void Tour::lift()
{
    touch(QEventPoint::State::Released);
}

bool Tour::press(const QString &name, int nth)
{
    if (!aim(name, nth))
        return false;
    mouse(QEvent::MouseMove, Qt::NoButton, Qt::NoButton);
    mouse(QEvent::MouseButtonPress, Qt::LeftButton, Qt::LeftButton);
    return true;
}

bool Tour::hover(const QString &name, int nth)
{
    if (!aim(name, nth))
        return false;
    mouse(QEvent::MouseMove, Qt::NoButton, Qt::NoButton);
    return true;
}

bool Tour::tapOther(const QString &name, int nth)
{
    if (!aim(name, nth))
        return false;
    mouse(QEvent::MouseMove, Qt::NoButton, Qt::NoButton);
    mouse(QEvent::MouseButtonPress, Qt::RightButton, Qt::RightButton);
    mouse(QEvent::MouseButtonRelease, Qt::RightButton, Qt::NoButton);
    return true;
}

bool Tour::aim(const QString &name, int nth)
{
    QQuickItem *item = find(name, nth);
    if (!item) {
        qCWarning(LOG) << "[tour] there is no" << name << nth;
        shot(QStringLiteral("failed"));
        finish(1);
        return false;
    }
    at_ = item->mapToScene(QPointF(item->width() / 2, item->height() / 2) + std::exchange(off_, {}));
    if (!QRectF({0, 0}, QSizeF(window_->size())).contains(at_)) {
        qCWarning(LOG) << "[tour]" << name << nth << "is outside the window" << at_;
        shot(QStringLiteral("failed"));
        finish(1);
        return false;
    }
    return true;
}

void Tour::release()
{
    mouse(QEvent::MouseButtonRelease, Qt::LeftButton, Qt::NoButton);
}

void Tour::cancel()
{
    if (QQuickItem *holder = window_->mouseGrabberItem())
        holder->ungrabMouse();
    // Nobody gets this one: it only says that no button is down.
    release();
}

bool Tour::tap(const QString &name, int nth)
{
    if (!press(name, nth))
        return false;
    release();
    return true;
}

bool Tour::hold(const QString &name, int x, int y, int ms, int nth)
{
    if (!press(name, nth))
        return false;
    move(x, y, ms);
    return true;
}

void Tour::move(int x, int y, int ms)
{
    const QPointF from = at_;
    constexpr int steps = 10;
    for (int i = 1; i <= steps; ++i) {
        at_ = from + QPointF(x, y) * i / steps;
        time_ += ms / steps;
        mouse(QEvent::MouseMove, Qt::NoButton, Qt::LeftButton);
    }
}

bool Tour::drag(const QString &name, int x, int y, int ms, int nth)
{
    if (!hold(name, x, y, ms, nth))
        return false;
    release();
    return true;
}

bool Tour::tapTwice(const QString &name, int nth)
{
    return tap(name, nth) && tap(name, nth);
}

bool Tour::wheel(const QString &name, bool up)
{
    QQuickItem *item = find(name);
    if (!item)
        return false;
    at_ = item->mapToScene(QPointF(item->width() / 2, item->height() / 2));
    QWheelEvent event(at_, window_->mapToGlobal(at_), {}, {0, up ? 120 : -120}, Qt::NoButton, Qt::ControlModifier, Qt::NoScrollPhase, false);
    QCoreApplication::sendEvent(window_, &event);
    return true;
}

QString Tour::overflow(const QString &name, int nth) const
{
    QQuickItem *item = find(name, nth);
    if (!item)
        return QStringLiteral("there is no ") + name;
    return outside(item, item->mapRectToScene({0, 0, item->width(), item->height()}));
}

void Tour::type(const QString &text)
{
    for (const QChar c : text) {
        QKeyEvent down(QEvent::KeyPress, 0, Qt::NoModifier, QString(c)), up(QEvent::KeyRelease, 0, Qt::NoModifier, QString(c));
        QCoreApplication::sendEvent(window_, &down);
        QCoreApplication::sendEvent(window_, &up);
    }
}

void Tour::key(int key, int modifiers)
{
    const auto with = Qt::KeyboardModifiers(modifiers);
    QKeyEvent down(QEvent::KeyPress, key, with), up(QEvent::KeyRelease, key, with);
    QCoreApplication::sendEvent(window_, &down);
    QCoreApplication::sendEvent(window_, &up);
}

static std::unique_ptr<QMimeData> filesAt(const QStringList &paths)
{
    QList<QUrl> urls;
    for (const QString &path : paths)
        urls.append(QUrl::fromLocalFile(path));
    auto data = std::make_unique<QMimeData>();
    data->setUrls(urls);
    return data;
}

void Tour::copyFiles(const QStringList &paths)
{
    QGuiApplication::clipboard()->setMimeData(filesAt(paths).release());
}

void Tour::copyPicture(const QString &path)
{
    QGuiApplication::clipboard()->setImage(QImage(path));
}

bool Tour::carry(const QString &name, const QStringList &paths)
{
    return carry(name, filesAt(paths));
}

bool Tour::carryText(const QString &name, const QString &text)
{
    auto data = std::make_unique<QMimeData>();
    data->setText(text);
    return carry(name, std::move(data));
}

bool Tour::carry(const QString &name, std::unique_ptr<QMimeData> data)
{
    const QQuickItem *item = find(name);
    if (!item) {
        qCWarning(LOG) << "[tour] there is no" << name;
        shot(QStringLiteral("failed"));
        finish(1);
        return false;
    }
    at_ = item->mapToScene(QPointF(item->width() / 2, item->height() / 2));
    carried_ = std::move(data);
#if QT_VERSION >= QT_VERSION_CHECK(6, 12, 0)
    const QPointF at = at_;
#else
    const QPoint at = at_.toPoint();
#endif
    QDragEnterEvent enter(at, Qt::CopyAction, carried_.get(), Qt::LeftButton, Qt::NoModifier);
    QCoreApplication::sendEvent(window_, &enter);
    QDragMoveEvent move(at, Qt::CopyAction, carried_.get(), Qt::LeftButton, Qt::NoModifier);
    QCoreApplication::sendEvent(window_, &move);
    return true;
}

void Tour::letDrop()
{
    QDropEvent drop(at_, Qt::CopyAction, carried_.get(), Qt::LeftButton, Qt::NoModifier);
    QCoreApplication::sendEvent(window_, &drop);
    carried_.reset();
}

void Tour::write(const QString &path, const QString &text)
{
    QFile file(path);
    if (!file.open(QIODevice::WriteOnly) || file.write(text.toUtf8()) < 0)
        qCWarning(LOG) << "[tour] cannot write" << path;
}

QString Tour::read(const QString &path) const
{
    QFile file(path);
    return file.open(QIODevice::ReadOnly) ? QString::fromUtf8(file.readAll()) : QString();
}

void Tour::finish(int code)
{
    QMetaObject::invokeMethod(qApp, [code] { QCoreApplication::exit(code); }, Qt::QueuedConnection);
}
