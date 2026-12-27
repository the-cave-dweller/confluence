// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#include "OfficialView.h"
#include "Paths.h"
#include <QFileInfo>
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
        if (first)
            Q_EMIT stateChanged();
    }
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
