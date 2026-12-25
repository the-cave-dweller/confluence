// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#pragma once
#include "Capture.h"

#include <QImage>
#include <QLocalSocket>
#include <QObject>
#include <QProcess>

// The video of a call. The daemon relays H.264 over a Unix socket, framed as
// `confluence_core::video` says; a gst-launch-1.0 process decodes the peer's
// pictures, and `Capture` encodes the camera's.
class VideoLink : public QObject
{
    Q_OBJECT
public:
    explicit VideoLink(const QString &socket, QObject *parent = nullptr);
    ~VideoLink() override;

    // Sends the pictures of a camera, as `Capture` does.
    quint64 open(const Shot &shot, const std::optional<Shot> &before) { return capture_->open(shot, before); }
    // Releases it and tells the peer.
    void close() { capture_->close(); }

Q_SIGNALS:
    // An empty picture once the peer stops its camera.
    void remotePicture(const QImage &picture);
    void localPicture(const QImage &picture);
    // What became of a camera, by the number `open` gave.
    void opened(quint64 number);
    void failed(quint64 number, bool back);
    void lost();

private:
    enum Kind : quint8 { Delta, Key, KeyRequest, Paused, Rotation };
    void readSocket();
    void readDecoder();
    void sendPicture(bool key, quint64 ms, const QByteArray &picture);
    void sendPacket(Kind kind, quint64 ms, const QByteArray &payload);

    QLocalSocket socket_;
    QProcess decoder_;
    std::shared_ptr<Capture> capture_;
    QByteArray decoded_;
    // Clockwise quarter turns the peer's pictures need.
    int turns_ = 0;
    // Pictures were left out, and one that does not need them was asked for.
    bool broken_ = false, asked_ = false;
};
