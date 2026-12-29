// SPDX-License-Identifier: MIT
#include "OfficialView.h"
#include "Paths.h"
#include <QFileInfo>
#include <QGuiApplication>
#include <QInputMethod>
#include <QInputMethodEvent>
#include <QKeyEvent>
#include <QJsonDocument>
#include <QJsonArray>
#include <QJsonObject>
#include <QPainter>
#include <QUrl>

static QByteArray line(const QJsonObject &obj) { return QJsonDocument(obj).toJson(QJsonDocument::Compact) + '\n'; }

OfficialView::OfficialView(QQuickItem *parent) : QQuickPaintedItem(parent)
{
    socket_.setReadBufferSize(48 * 1024 * 1024 + 8192);
    connect(&socket_, &QLocalSocket::readyRead, this, &OfficialView::read);
    connect(&socket_, &QLocalSocket::errorOccurred, this, [this] { if (running_) finish(true); });
    connect(&socket_, &QLocalSocket::disconnected, this, [this] { if (running_) finish(true); });
}

void OfficialView::start(const QString &action, const QString &file)
{
    stop();
    control_ = action == "status" || action == "hide" || action == "show";
    running_ = true;
    const QString path = QFileInfo(paths::socketPath()).absolutePath() + "/official.sock";
    socket_.connectToServer(path);
    if (running_) {
        if (action == "stickers") {
            const QJsonObject pack = QJsonDocument::fromJson(file.toUtf8()).object();
            socket_.write(line({{"action", action}, {"pack", pack}}));
            return;
        }
        const QString local = file.startsWith("file:") ? QUrl(file).toLocalFile() : file;
        socket_.write(line({{"action",action},{"file",local}}));
    }
}

void OfficialView::finish(bool failure)
{
    running_ = false;
    setEditor(0, 0);
    socket_.abort();
    image_ = {};
    controls_.clear();
    revision_ = 0;
    next_ = {};
    held_ = false;
    failed_ = failure;
    update();
    Q_EMIT stateChanged();
    if (control_ && failure)
        Q_EMIT permission(false, false);
}

void OfficialView::stop() { finish(false); }

void OfficialView::read()
{
    while (running_) {
        if (!next_.isValid()) {
            if (!socket_.canReadLine()) {
                if (socket_.bytesAvailable() > 131072)
                    finish(true);
                return;
            }
            const auto h = QJsonDocument::fromJson(socket_.readLine(131072)).object();
            if (h["v"].toInt() != 1 || !h["ok"].toBool())
                return finish(true);
            const QString result = h["result"].toString();
            if (result == "added" || result == "cancelled") {
                finish(false);
                Q_EMIT packResult(result == "added");
                return;
            }
            if (control_) {
                finish(false);
                Q_EMIT permission(h["allowed"].toBool() && h["provider"].toString() == "confluence", h["hidden"].toBool());
                return;
            }
            if (h["size"].toInt(-1) == 0) {
                const QJsonArray rows = h["controls"].toArray();
                revision_ = h["revision"].toInteger();
                if (rows.isEmpty() || rows.size() > 48 || revision_ <= 0)
                    return finish(true);
                for (const auto &entry : rows)
                    if (entry.toArray().size() != 3) return finish(true);
                setEditor(0, 0);
                held_ = false;
                image_ = {};
                controls_ = rows.toVariantList();
                update();
                Q_EMIT stateChanged();
                continue;
            }
            const int w = h["width"].toInt(), ht = h["height"].toInt();
            if (w < 1 || ht < 1 || w > 8192 || ht > 8192 || w * ht > 12 * 1024 * 1024 || h["size"].toInt() != w * ht * 4)
                return finish(true);
            nextEditor_ = h.contains("editor") ? h["editor"].toInt(9) : -1;
            if (h.contains("editor") && (nextEditor_ < 0 || nextEditor_ > 8))
                return finish(true);
            nextTap_ = h["editorTap"].toInteger();
            next_ = QSize(w,ht);
        }
        const int length = next_.width() * next_.height() * 4;
        if (socket_.bytesAvailable() < length)
            return;
        QImage frame(next_,QImage::Format_ARGB32);
        if (frame.isNull() || socket_.read(reinterpret_cast<char *>(frame.bits()), length) != length)
            return finish(true);
        const bool first = image_.isNull();
        controls_.clear();
        revision_ = 0;
        image_ = std::move(frame);
        next_ = {};
        update();
        const bool changed = editor_ != nextEditor_;
        setEditor(nextEditor_, nextTap_);
        if (first || changed)
            Q_EMIT stateChanged();
    }
}

// -1 is an older ARTON host. It accepts direct typing, but only the
// explicit keyboard button should bring up a panel on that host.
void OfficialView::setEditor(int kind, qint64 tap)
{
    if (editor_ == kind && tap_ == tap) return;
    const bool tapped = tap > 0 && tap != tap_;
    editor_ = kind;
    tap_ = tap;
    auto *im = QGuiApplication::inputMethod();
    if (kind == 8) return;
    if (!kind && hasActiveFocus()) {
        im->reset();
        im->hide();
    }
    setFlag(ItemAcceptsInputMethod, kind > 0);
    if (hasActiveFocus()) im->update(Qt::ImEnabled | Qt::ImHints);
    if (kind > 0 && tapped) keyboard();
}

void OfficialView::keyboard()
{
    if (!editable() || !running_ || !isVisible() || !isEnabled()) return;
    forceActiveFocus(Qt::MouseFocusReason);
    setFlag(ItemAcceptsInputMethod, true);
    if (!hasActiveFocus()) return;
    auto *im = QGuiApplication::inputMethod();
    im->update(Qt::ImEnabled | Qt::ImHints);
    im->show();
}

QVariant OfficialView::inputMethodQuery(Qt::InputMethodQuery query) const
{
    if (query == Qt::ImEnabled) return editable() && flags().testFlag(ItemAcceptsInputMethod);
    if (query == Qt::ImHints) {
        Qt::InputMethodHints hints = Qt::ImhSensitiveData | Qt::ImhNoPredictiveText | Qt::ImhNoAutoUppercase;
        if (editor_ == 2 || editor_ == 7) hints |= Qt::ImhHiddenText;
        if (editor_ == 3) hints |= Qt::ImhFormattedNumbersOnly;
        if (editor_ == 4) hints |= Qt::ImhEmailCharactersOnly;
        if (editor_ == 5) hints |= Qt::ImhUrlCharactersOnly;
        if (editor_ == 6) hints |= Qt::ImhDialableCharactersOnly;
        if (editor_ == 7) hints |= Qt::ImhDigitsOnly;
        return QVariant::fromValue(hints);
    }
    return QQuickPaintedItem::inputMethodQuery(query);
}

void OfficialView::inputMethodEvent(QInputMethodEvent *event)
{
    const int count = event->replacementLength();
    if (!running_ || !hasActiveFocus() || !editable() || count < 0 || count > 32 || event->replacementStart() != -count) {
        event->ignore();
        return;
    }
    for (int i = 0; i < count; ++i) input("backspace");
    input("text", event->commitString());
    event->accept();
}

void OfficialView::keyPressEvent(QKeyEvent *event)
{
    if (!hasActiveFocus() || !editable() || !running_
        || (event->modifiers() & (Qt::ControlModifier | Qt::MetaModifier | Qt::AltModifier))) {
        event->ignore();
        return;
    }
    switch (event->key()) {
    case Qt::Key_Backspace: input("backspace"); break;
    case Qt::Key_Return:
    case Qt::Key_Enter: input("enter"); break;
    default:
        if (event->text().isEmpty() || event->text().front().category() == QChar::Other_Control) {
            event->ignore();
            return;
        }
        input("text", event->text());
    }
    event->accept();
}

QRectF OfficialView::target() const
{
    if (image_.isNull()) return {};
    const QSizeF scaled = QSizeF(image_.size()).scaled(size(), Qt::KeepAspectRatio);
    return {(width() - scaled.width()) / 2, (height() - scaled.height()) / 2, scaled.width(), scaled.height()};
}

void OfficialView::paint(QPainter *painter)
{
    if (!image_.isNull()) {
        painter->setRenderHint(QPainter::SmoothPixmapTransform);
        painter->drawImage(target(), image_);
    }
}

void OfficialView::input(const QString &op, const QString &text)
{
    if (!ready() || !running_) return;
    if (op != "text") {
        socket_.write(line({{"op", op}}));
        return;
    }
    if (text.contains(QChar::Null)) return;
    QString part;
    for (char32_t c : text.toUcs4()) {
        if (part.size() >= 256) {
            socket_.write(line({{"op", op},{"text",part}}));
            part.clear();
        }
        part += QString::fromUcs4(&c,1);
    }
    if (!part.isEmpty()) socket_.write(line({{"op", op},{"text",part}}));
}

void OfficialView::pointer(const QString &op, double x, double y)
{
    const auto box = target();
    if (box.isEmpty()) return;
    if (op == "down") held_ = box.contains(x, y);
    if (!held_) return;
    if (op == "down") forceActiveFocus(Qt::MouseFocusReason);
    if (op == "up" || op == "cancel") held_ = false;
    if (op == "cancel") return input(op);
    if (op == "move" && socket_.bytesToWrite() > 8192) return;
    int ix = qBound(0,int((x - box.x()) * image_.width() / box.width()),image_.width() - 1);
    int iy = qBound(0,int((y - box.y()) * image_.height() / box.height()),image_.height() - 1);
    socket_.write(line({{"op",op},{"x",ix},{"y",iy}}));
}

void OfficialView::activate(int index, int choice)
{
    if (!running_ || index < 0 || index >= controls_.size() || revision_ <= 0) return;
    const auto control = controls_[index].toList();
    if (control.size() != 3 || !control[2].toBool()) return;
    QJsonObject event{{"op","activate"},{"revision",revision_},{"index",index}};
    if (choice >= 0) event.insert("choice", choice);
    socket_.write(line(event));
}
