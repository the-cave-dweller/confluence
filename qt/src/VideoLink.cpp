// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
#include "VideoLink.h"

#include "Log.h"

#include <QTransform>
#include <QSocketNotifier>
#include <QtEndian>
#include <algorithm>
#include <fcntl.h>
#include <unistd.h>

namespace {

constexpr int HEADER = 13;
constexpr quint32 MAX_PAYLOAD = 4 * 1024 * 1024;
constexpr QSize PREVIEW(160, 120);

bool hasElement(const char *name)
{
    return QProcess::execute(QStringLiteral("gst-inspect-1.0"), {QStringLiteral("--exists"), QLatin1String(name)}) == 0;
}

// The first H.264 encoder this system has, with low-latency settings.
// WhatsApp takes Constrained Baseline with the parameter sets repeated.
QString encoder()
{
    static const QString found = [] {
        const std::pair<const char *, const char *> known[] = {
            {"x264enc", "x264enc tune=zerolatency speed-preset=ultrafast bitrate=500 key-int-max=30 bframes=0 ! video/x-h264,profile=constrained-baseline"},
            {"openh264enc", "openh264enc bitrate=500000 gop-size=30 complexity=low rate-control=bitrate"},
            {"v4l2h264enc", "v4l2h264enc"},
            {"vah264enc", "vah264enc bitrate=500 key-int-max=30"},
        };
        for (const auto &[name, description] : known)
            if (hasElement(name))
                return QString::fromLatin1(description);
        return QString();
    }();
    return found;
}

// A planar 4:2:0 picture, BT.601, to RGB.
QImage fromYuv(const uchar *data, QSize size)
{
    const int w = size.width(), h = size.height(), cw = (w + 1) / 2;
    const uchar *u = data + w * h, *v = u + cw * ((h + 1) / 2);
    QImage image(size, QImage::Format_RGB32);
    const auto byte = [](int value) { return uint(std::clamp(value >> 8, 0, 255)); };
    for (int y = 0; y < h; ++y) {
        auto *line = reinterpret_cast<QRgb *>(image.scanLine(y));
        for (int x = 0; x < w; ++x) {
            const int c = 298 * (data[y * w + x] - 16) + 128, d = u[y / 2 * cw + x / 2] - 128, e = v[y / 2 * cw + x / 2] - 128;
            line[x] = 0xff000000u | byte(c + 409 * e) << 16 | byte(c - 100 * d - 208 * e) << 8 | byte(c + 516 * d);
        }
    }
    return image;
}

} // namespace

VideoLink::VideoLink(const QString &socket, bool camera, QObject *parent)
    : QObject(parent)
{
    clock_.start();
    connect(&socket_, &QLocalSocket::readyRead, this, &VideoLink::readSocket);
    connect(&socket_, &QLocalSocket::errorOccurred, this, [this] { qCWarning(LOG) << "[video] socket:" << socket_.errorString(); });
    socket_.connectToServer(socket);

    decoder_.setProcessChannelMode(QProcess::ForwardedErrorChannel);
    connect(&decoder_, &QProcess::readyReadStandardOutput, this, &VideoLink::readDecoder);
    connect(&decoder_, &QProcess::errorOccurred, this, [this] { qCWarning(LOG) << "[video] decoder:" << decoder_.errorString(); });
    decoder_.start(QStringLiteral("gst-launch-1.0"),
        QProcess::splitCommand(QStringLiteral("-q fdsrc fd=0 do-timestamp=true ! video/x-h264,stream-format=byte-stream ! h264parse ! decodebin"
                                              " ! videoconvert ! video/x-raw,format=I420 ! y4menc ! fdsink fd=1 sync=false")));
    if (camera)
        startCamera();
}

VideoLink::~VideoLink()
{
    stopCamera();
    decoder_.disconnect(this);
    decoder_.kill();
    decoder_.waitForFinished(1000);
    socket_.disconnect(this);
    socket_.abort();
}

void VideoLink::sendPacket(Kind kind, const QByteArray &payload)
{
    char header[HEADER];
    header[0] = char(kind);
    qToBigEndian<quint64>(quint64(clock_.elapsed()), header + 1);
    qToBigEndian<quint32>(quint32(payload.size()), header + 9);
    // A stuck reader loses pictures instead of filling the memory.
    if (socket_.state() == QLocalSocket::ConnectedState && socket_.bytesToWrite() < MAX_PAYLOAD) {
        socket_.write(header, HEADER);
        socket_.write(payload);
    }
}

void VideoLink::readSocket()
{
    while (socket_.bytesAvailable() >= HEADER) {
        const QByteArray header = socket_.peek(HEADER);
        const quint32 length = qFromBigEndian<quint32>(header.constData() + 9);
        if (length > MAX_PAYLOAD) {
            qCWarning(LOG) << "[video] bad packet from the daemon";
            socket_.abort();
            return;
        }
        if (socket_.bytesAvailable() < qint64(HEADER + length))
            return;
        socket_.skip(HEADER);
        const QByteArray payload = socket_.read(length);
        switch (Kind(header[0])) {
        case Delta:
        case Key:
            decoder_.write(payload);
            break;
        case Paused:
            Q_EMIT remotePicture({});
            break;
        case Rotation:
            turns_ = payload.isEmpty() ? 0 : payload[0] & 3;
            break;
        case KeyRequest: // the encoder makes a key picture every two seconds
        default: // from a later version of the daemon
            break;
        }
    }
}

void VideoLink::readDecoder()
{
    decoded_ += decoder_.readAllStandardOutput();
    QImage last;
    qsizetype at = 0;
    while (at < decoded_.size()) {
        const qsizetype end = decoded_.indexOf('\n', at);
        if (end < 0)
            break;
        const QByteArray line = decoded_.mid(at, end - at);
        if (line.startsWith("YUV4MPEG2")) {
            const QList<QByteArray> fields = line.split(' ');
            for (const QByteArray &field : fields) {
                if (field.startsWith('W'))
                    decodedSize_.setWidth(field.mid(1).toInt());
                else if (field.startsWith('H'))
                    decodedSize_.setHeight(field.mid(1).toInt());
            }
            at = end + 1;
            continue;
        }
        if (!line.startsWith("FRAME") || decodedSize_.isEmpty()) {
            qCWarning(LOG) << "[video] unexpected output of the decoder";
            decoder_.kill();
            decoded_.clear();
            return;
        }
        const int w = decodedSize_.width(), h = decodedSize_.height();
        const qsizetype bytes = w * h + 2 * ((w + 1) / 2) * ((h + 1) / 2);
        if (decoded_.size() - end - 1 < bytes)
            break;
        // Only the newest one is worth converting.
        if (decoded_.size() - end - 1 < 2 * bytes)
            last = fromYuv(reinterpret_cast<const uchar *>(decoded_.constData()) + end + 1, decodedSize_);
        at = end + 1 + bytes;
    }
    decoded_.remove(0, at);
    if (!last.isNull())
        Q_EMIT remotePicture(turns_ ? last.transformed(QTransform().rotate(90 * turns_)) : last);
}

void VideoLink::setCamera(bool on)
{
    if (on == (camera_ != nullptr))
        return;
    if (on) {
        startCamera();
    } else {
        stopCamera();
        sendPacket(Paused, {});
        Q_EMIT localPicture({});
    }
}

void VideoLink::startCamera()
{
    const QString codec = encoder();
    if (codec.isEmpty()) {
        qCWarning(LOG) << "[video] GStreamer has no H.264 encoder installed";
        return;
    }
    int ends[2];
    if (::pipe2(ends, O_CLOEXEC | O_NONBLOCK) != 0)
        return;
    previewEnd_ = ends[0];
    preview_ = new QSocketNotifier(previewEnd_, QSocketNotifier::Read, this);
    connect(preview_, &QSocketNotifier::activated, this, &VideoLink::readPreview);

    encoded_.clear();
    previewed_.clear();
    camera_ = new QProcess(this);
    camera_->setProcessChannelMode(QProcess::ForwardedErrorChannel);
    // The small preview goes out through a descriptor of its own.
    camera_->setChildProcessModifier([end = ends[1]] {
        ::dup2(end, 3);
        ::fcntl(3, F_SETFL, 0);
    });
    connect(camera_, &QProcess::readyReadStandardOutput, this, &VideoLink::readEncoder);
    connect(camera_, &QProcess::finished, this, [this] { qCWarning(LOG) << "[video] the camera stopped"; });
    // Phones differ in how their camera shows up; let it be overridden.
    const QString source = qEnvironmentVariable("CONFLUENCE_CAMERA", QStringLiteral("autovideosrc"));
    camera_->start(QStringLiteral("gst-launch-1.0"),
        QProcess::splitCommand(QStringLiteral("-q %1 ! videoconvert ! videoscale ! videorate ! video/x-raw,width=640,height=480,framerate=15/1 ! tee name=t"
                                              " t. ! queue leaky=downstream max-size-buffers=2 ! videoconvert ! videoscale"
                                              " ! video/x-raw,format=BGRx,width=%2,height=%3 ! fdsink fd=3 sync=false"
                                              " t. ! queue leaky=downstream max-size-buffers=4 ! videoconvert ! video/x-raw,format=I420 ! %4"
                                              " ! h264parse config-interval=-1 ! video/x-h264,stream-format=byte-stream,alignment=au ! fdsink fd=1 sync=false")
                                   .arg(source)
                                   .arg(PREVIEW.width())
                                   .arg(PREVIEW.height())
                                   .arg(codec)));
    ::close(ends[1]);
}

void VideoLink::stopCamera()
{
    if (!camera_)
        return;
    camera_->disconnect(this);
    camera_->kill();
    camera_->waitForFinished(1000);
    camera_->deleteLater();
    camera_ = nullptr;
    delete preview_;
    preview_ = nullptr;
    ::close(previewEnd_);
    previewEnd_ = -1;
}

// Cuts the byte stream into access units, one per packet: a new one starts
// with the first parameter set, delimiter or first slice after a slice.
void VideoLink::readEncoder()
{
    encoded_ += camera_->readAllStandardOutput();
    bool sliceSeen = false, key = false;
    qsizetype start = 0, at = 0;
    const char *data = encoded_.constData();
    while ((at = encoded_.indexOf(QByteArrayView("\0\0\1", 3), at)) >= 0 && at + 4 < encoded_.size()) {
        const int type = data[at + 3] & 0x1f;
        const bool slice = type == 1 || type == 5;
        const bool opens = (type >= 6 && type <= 9) || (slice && (data[at + 4] & 0x80));
        if (sliceSeen && opens) {
            // A start code of four bytes begins one earlier.
            const qsizetype cut = at > 0 && data[at - 1] == 0 ? at - 1 : at;
            sendPacket(key ? Key : Delta, encoded_.mid(start, cut - start));
            start = cut;
            sliceSeen = key = false;
        }
        sliceSeen |= slice;
        key |= type == 5;
        at += 3;
    }
    encoded_.remove(0, start);
}

void VideoLink::readPreview()
{
    char buffer[65536];
    for (;;) {
        const ssize_t got = ::read(previewEnd_, buffer, sizeof buffer);
        if (got == 0)
            preview_->setEnabled(false);
        if (got <= 0)
            break;
        previewed_.append(buffer, got);
    }
    constexpr qsizetype bytes = PREVIEW.width() * PREVIEW.height() * 4;
    const qsizetype whole = previewed_.size() / bytes;
    if (whole == 0)
        return;
    const auto *newest = reinterpret_cast<const uchar *>(previewed_.constData()) + (whole - 1) * bytes;
    // Mirrored, as one expects to see oneself.
    Q_EMIT localPicture(QImage(newest, PREVIEW.width(), PREVIEW.height(), QImage::Format_RGB32).transformed(QTransform::fromScale(-1, 1)));
    previewed_.remove(0, whole * bytes);
}
