// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#pragma once
#include <QElapsedTimer>
#include <QImage>
#include <QLocalSocket>
#include <QObject>
#include <QProcess>

class QSocketNotifier;

// The video of a call. The daemon relays H.264 over a Unix socket, framed as
// `confluence_core::video` says; two gst-launch-1.0 processes decode the
// peer's pictures and encode the camera's.
class VideoLink : public QObject
{
    Q_OBJECT
public:
    VideoLink(const QString &socket, bool camera, QObject *parent);
    ~VideoLink() override;
    // Off releases the device and tells the peer.
    void setCamera(bool on);

Q_SIGNALS:
    // An empty picture once the peer stops its camera.
    void remotePicture(const QImage &picture);
    void localPicture(const QImage &picture);

private:
    enum Kind : quint8 { Delta, Key, KeyRequest, Paused, Rotation };
    void readSocket();
    void readDecoder();
    void readEncoder();
    void readPreview();
    void sendPacket(Kind kind, const QByteArray &payload);
    void startCamera();
    void stopCamera();

    QLocalSocket socket_;
    QProcess decoder_;
    QProcess *camera_ = nullptr;
    QSocketNotifier *preview_ = nullptr;
    int previewEnd_ = -1;
    QByteArray decoded_, encoded_, previewed_;
    QSize decodedSize_;
    // Clockwise quarter turns the peer's pictures need.
    int turns_ = 0;
    QElapsedTimer clock_;
};
